//! The `bridge-supervisor` thread, the supervisor state machine, CONFIG apply, reconnect, flash hand-off,
//! telemetry, and the public [`Bridge`] API (design sections 6 and 7).
//!
//! ```text
//! shell -- Command (crossbeam channel, never blocks) --> supervisor -- InputCtl / Handoff rings --> bridge-input
//! shell <-- BridgeEvent (sink callback) ------------- supervisor <-- PumpEvent / samples / LiveState -- bridge-input
//!                                                     supervisor <-- RxEvent ring + LinkShared atomics -- bridge-rx
//! ```
//!
//! `running` is the user's wish ([`Command::Start`] / [`Command::Stop`]). While it is on, the supervisor keeps
//! both devices acquired as soon as they are present, independently: the pad (opened and set up here, then
//! handed to the input thread) and the ESP32 link (opened here, its RX thread started here, its write half
//! handed to the input thread). Nothing here ever writes to the serial port itself: COMMAND and CONFIG
//! frames travel through the input thread's control ring, so the port has one writer.
//!
//! The state machine is a plain struct, [`Supervisor`], driven by [`Supervisor::handle`] and
//! [`Supervisor::tick`]: the thread calls them from a `recv_timeout` loop (30 Hz tick), tests call them on a
//! virtual clock. Everything it needs from the OS is behind a trait ([`BridgeDeps`]).
//!
//! Timing (design section 7, Python timeouts): first STATUS within 10 s of opening, asked for every 500 ms;
//! then every 5 s with a "no bridge firmware" problem shown; pairing 10 s + 10 s with a 500 ms resend;
//! CONFIG reply wait 1.5 s; pad search every 1 s and link search every 2 s while missing, every 250 ms for
//! 2 s after a hot-plug event.

use std::any::Any;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender};
use procon_boards::DeviceFacts;
use procon_protocol::{
    encode_command, encode_config, CFG_RESET, CMD_INFO, CMD_PAIR, CMD_STATUS, STATUS_NAMES,
};
use rtrb::Consumer;

use crate::board::{self, BoardChoice, BoardInputs, DetectView, Detected, EspInfo};
use crate::discovery::{
    choose_port, pad_candidates, PadBus, PortChoice, PortEntry, PortInfo, PortLister,
    SerialportLister,
};
use crate::hid::{
    open_pad, pc_mode_receiver_present, HidBackend, HidEntry, HidapiBackend, PadOpenError,
    PadOpenOptions,
};
use crate::io::{
    Clock, Handoff, HidPort, InfoEvent, InputCtl, LinkShared, MonotonicClock, PadLost, RxEvent,
    StatusSnapshot,
};
use crate::link::null::Null;
use crate::link::{LinkCloser, LinkCounters, LinkOpener, OpenError, SystemLinkOpener};
use crate::pairing::{PairAction, Pairing};
use crate::pump::{spawn_input, InputThread};
use crate::rx::{spawn_rx, RxThread};
use crate::settings::Settings;
use crate::state::{
    config_entries, BridgeEvent, BridgeState, CalibrationSource, Candidates, Command, ConfigReply,
    ControllerState, EspState, FlashJob, FlashProgress, FlashRunner, LatencySecond, LinkProblem,
    LinkProblemKind, LiveFrame, LogLine, LogSource, Phase, SwitchStatus,
};
use crate::stats::{format_line, format_summary, header, LatencyStats};
use crate::sys::{self, PriorityPref, ProcessTuning};
use crate::telemetry::{input_channel, PumpEvent, SupervisorEnds};

/// The tick period (30 Hz). Ticks run on a fixed grid of this period ([`TickGrid`]), not "this long after the
/// last one": a wait of 33 ms that ends 0.3 ms late and a live period of 33.3 ms never meet.
pub const TICK_SECS: f64 = 1.0 / 30.0;
/// Lines the in-memory log keeps (the page's Log panel, `get_log`).
pub const LOG_RING: usize = 500;
/// Pad search period while no pad is open.
pub const PAD_POLL: f64 = 1.0;
/// Port search period while no link is open.
pub const LINK_POLL: f64 = 2.0;
/// Search period right after a hot-plug event, and how long it lasts (an arrival can precede usability).
pub const RESCAN_POLL: f64 = 0.25;
pub const RESCAN_WINDOW: f64 = 2.0;
/// Seconds without any STATUS after opening before "no bridge firmware" is shown; then asked again this
/// often.
pub const NO_FIRMWARE_AFTER: f64 = 10.0;
pub const NO_FIRMWARE_RETRY: f64 = 5.0;
/// Seconds to wait for the `cfg` LOG replies after the CONFIG frames (Python `CFG_REPLY_TIMEOUT`).
pub const CFG_REPLY_TIMEOUT: f64 = 1.5;
/// COMMAND 0x03 (request INFO) goes out when the first STATUS arrives, then this many times in all, this
/// far apart. A firmware that has not answered 0.5 s after the last one is a legacy firmware (protocol 1,
/// 0.2.x): `docs/V2-DESIGN.md` 4.3.
pub const INFO_REQUESTS: u8 = 3;
pub const INFO_RESEND: f64 = 0.5;
/// An INFO with an all-zero BD address (a first boot: Bluetooth has not started yet) is asked for again after
/// these many seconds, one request each; a STATUS in state 2 or more asks at once. The address is final then.
pub const INFO_RECHECK: [f64; 3] = [2.0, 4.0, 8.0];
/// What a legacy firmware logs for COMMAND 0x03. The app asked for it, so the user does not need to read it.
const LEGACY_UNKNOWN_COMMAND: &str = "command: unknown 0x03";
/// A `write-fails` problem stays shown this long after the last bad write.
pub const WRITE_FAIL_HOLD: f64 = 5.0;
/// The summary keeps at most this many measured values (intervals, PC times, round trips and STATS
/// together, 8 bytes each: about 16 MB); then it starts over, so a tray app can run for days. With a pad
/// at 250 Hz that is about an hour; without a pad only the round trips and STATS accumulate (10 and 1
/// per second).
pub const SUMMARY_CAP: usize = 2 << 20;
/// Pending log lines go out at most this often.
const LOG_FLUSH: f64 = 0.25;
/// Live frames go out at 30 Hz.
const LIVE_PERIOD: f64 = 1.0 / 30.0;
/// A tick this much before the live frame is due still sends it: a tick that comes a little early (the timer
/// resolution, a command's extra tick) must not push the frame to the next tick, which halves the rate.
const LIVE_SLACK: f64 = LIVE_PERIOD / 4.0;
/// How long closing a link waits for the input thread to let go of its write half.
const RELEASE_WAIT: Duration = Duration::from_secs(2);

pub const PC_MODE_HINT: &str = "The SCUF receiver is in PC mode: switch it to PS5 mode for gyro.";
pub const CANNOT_OPEN_HINT: &str = "Windows lists the controller but it cannot be opened: another program holds it exclusively, or it is hidden (HidHide, DS4Windows exclusive mode).";

// ------------------------------------------------------------------ options

/// How the bridge is built beyond the user's settings.
#[derive(Debug, Clone, Copy)]
pub struct BridgeOptions {
    /// Scheduling of the input thread (`headless --priority`).
    pub priority: PriorityPref,
    /// `--no-serial`: no port is opened, INPUT frames are encoded and dropped.
    pub no_serial: bool,
    /// Python `pair_pending`: a pairing that failed starts again when the next link answers.
    pub pair_retry: bool,
    /// Also emit one Python-identical `--latency` line per second ([`BridgeEvent::LatencyLine`]).
    pub latency_text: bool,
}

impl Default for BridgeOptions {
    fn default() -> Self {
        BridgeOptions {
            priority: sys::DEFAULT_PRIORITY,
            no_serial: false,
            pair_retry: false,
            latency_text: false,
        }
    }
}

/// The input side the supervisor starts and stops: the real one runs `bridge-input` on a thread with the
/// scheduling of `sys`; tests drive a `Pump` by hand.
pub trait InputHost {
    /// Start the input side. Returns the supervisor's ends of the hand-off and log lines about what was
    /// tuned.
    fn start(&mut self) -> Result<(SupervisorEnds, Vec<String>), String>;
    /// After a stop was requested (`InputCtl::Stop` and the stop flag): wait for it to end.
    fn stop(&mut self);
    /// Called while the supervisor waits for the input thread to apply a hand-off.
    fn sync(&mut self) {
        thread::sleep(Duration::from_millis(1));
    }
}

/// The real [`InputHost`]: process tuning and the `bridge-input` thread.
pub struct ThreadHost {
    clock: Arc<dyn Clock>,
    pref: PriorityPref,
    thread: Option<InputThread>,
    tuning: Option<ProcessTuning>,
}

impl ThreadHost {
    pub fn new(clock: Arc<dyn Clock>, pref: PriorityPref) -> Self {
        ThreadHost {
            clock,
            pref,
            thread: None,
            tuning: None,
        }
    }
}

impl InputHost for ThreadHost {
    fn start(&mut self) -> Result<(SupervisorEnds, Vec<String>), String> {
        let tuning = sys::tune_process();
        let line = format!("process tuning: {}", tuning.report().describe());
        let (ends, sup) = input_channel();
        let thread = spawn_input(Arc::clone(&self.clock), ends, self.pref)
            .map_err(|e| format!("cannot start the input thread: {e}"))?;
        self.thread = Some(thread);
        self.tuning = Some(tuning);
        Ok((sup, vec![line]))
    }

    fn stop(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.stop_and_join();
        }
        self.tuning = None; // timer, priority class and throttling go back
    }
}

/// Everything the supervisor takes from the OS.
pub struct BridgeDeps {
    pub clock: Arc<dyn Clock>,
    pub hid: Box<dyn HidBackend>,
    pub ports: Box<dyn PortLister>,
    pub links: Box<dyn LinkOpener>,
    pub host: Box<dyn InputHost>,
}

impl BridgeDeps {
    /// hidapi, the serial port list, `link::open_link` and the `bridge-input` thread.
    pub fn system(pref: PriorityPref) -> BridgeDeps {
        let clock: Arc<dyn Clock> = Arc::new(MonotonicClock::new());
        BridgeDeps {
            hid: Box::new(SystemHid::default()),
            ports: Box::new(SerialportLister),
            links: Box::new(SystemLinkOpener),
            host: Box::new(ThreadHost::new(Arc::clone(&clock), pref)),
            clock,
        }
    }
}

/// hidapi, started on first use: the supervisor owns it, a failure to initialise is reported and retried.
#[derive(Default)]
pub struct SystemHid {
    backend: Option<HidapiBackend>,
}

impl SystemHid {
    fn backend(&mut self) -> Result<&mut HidapiBackend, String> {
        if self.backend.is_none() {
            self.backend = Some(HidapiBackend::new()?);
        }
        self.backend.as_mut().ok_or_else(|| "hidapi".to_string())
    }
}

impl HidBackend for SystemHid {
    fn enumerate(&mut self) -> Result<Vec<HidEntry>, String> {
        self.backend()?.enumerate()
    }

    fn open(&mut self, entry: &HidEntry) -> Result<Box<dyn HidPort>, PadLost> {
        self.backend().map_err(PadLost)?.open(entry)
    }
}

// ------------------------------------------------------------------- slots

struct PadSlot {
    path: String,
    name: String,
    vid: u16,
    pid: u16,
    layout: crate::parse::Format,
    bluetooth: bool,
    calibrated: bool,
    has_motors: bool,
}

struct LinkSlot {
    port: PortEntry,
    /// A [`Null`] link (`--no-serial`): nothing to read, nothing to ask.
    null: bool,
    shared: Arc<LinkShared>,
    closer: Option<LinkCloser>,
    counters: Arc<LinkCounters>,
    rx: Option<RxThread>,
    rx_events: Option<Consumer<RxEvent>>,
    opened_at: f64,
    next_ask: f64,
    /// A STATUS frame has arrived on this link.
    ready: bool,
    outdated: bool,
    last_status: Option<(u8, u8)>,
    bad_seen: u64,
    write_fail_until: f64,
    // INFO (protocol revision 2)
    /// COMMAND 0x03 frames sent on this link.
    info_sent: u8,
    /// When the next request (or, after the last one, the "legacy" verdict) is due.
    info_next: f64,
    /// An INFO frame arrived on this link.
    info_got: bool,
    /// The firmware did not answer [`INFO_REQUESTS`] requests: protocol 1.
    info_legacy: bool,
    /// An INFO had an all-zero BD address: ask again at this time.
    info_recheck: Option<f64>,
    info_rechecks: usize,
    bad_info_logged: bool,
}

impl LinkSlot {
    fn new(
        port: PortEntry,
        null: bool,
        shared: Arc<LinkShared>,
        counters: Arc<LinkCounters>,
        now: f64,
    ) -> LinkSlot {
        LinkSlot {
            port,
            null,
            shared,
            closer: None,
            counters,
            rx: None,
            rx_events: None,
            opened_at: now,
            next_ask: f64::INFINITY,
            ready: null,
            outdated: false,
            last_status: None,
            bad_seen: 0,
            write_fail_until: f64::NEG_INFINITY,
            info_sent: 0,
            info_next: f64::INFINITY,
            info_got: false,
            info_legacy: false,
            info_recheck: None,
            info_rechecks: 0,
            bad_info_logged: false,
        }
    }
}

/// What the app knows of the board behind a port. It outlives the link (a flash, a reset, a hot-plug of the
/// same port) and starts over for another port.
#[derive(Default)]
struct Identity {
    /// The port the facts below belong to.
    port: Option<String>,
    /// The last INFO, as the page shows it.
    info: Option<EspInfo>,
    /// The firmware did not answer INFO (protocol 1).
    legacy: bool,
    /// The last chip detection on this port.
    detected: Option<Detected>,
    /// What "Detect board" shows: running, found, unsupported, failed.
    detect: Option<DetectView>,
}

/// CONFIG frames sent and what the firmware answered.
#[derive(Default)]
struct ConfigTrack {
    sent: Vec<(u8, u16)>,
    replies: Vec<(u8, ConfigReply)>,
    deadline: Option<f64>,
    replies_before: u32,
}

/// `cfg 0x01=8` / `cfg 0x01 rejected` / `cfg 0xFF reset: ...` -> `(key, reply)`.
pub fn parse_cfg_reply(text: &str) -> Option<(u8, ConfigReply)> {
    let rest = text.strip_prefix("cfg 0x")?;
    let hex = rest.get(..2)?;
    let key = u8::from_str_radix(hex, 16).ok()?;
    let tail = &rest[2..];
    if tail.starts_with(" rejected") {
        Some((key, ConfigReply::Rejected))
    } else if tail.starts_with('=') || tail.starts_with(" reset") {
        Some((key, ConfigReply::Applied))
    } else {
        None
    }
}

enum Msg {
    Cmd(Command),
    Summary(Sender<Vec<String>>),
    ListDevices(Sender<Candidates>),
    FlashProgress(FlashProgress),
    FlashDone(Result<(), String>),
    /// The chip detection of a port ended.
    DetectDone(String, Result<DeviceFacts, String>),
}

/// State shared with the [`Bridge`] handle: the last published state and the log ring.
struct BridgeShared {
    state: Mutex<BridgeState>,
    log: Mutex<VecDeque<LogLine>>,
}

// -------------------------------------------------------------- supervisor

type Sink = Arc<dyn Fn(BridgeEvent) + Send + Sync>;

/// The supervisor state machine. See the module docs.
pub struct Supervisor {
    clock: Arc<dyn Clock>,
    sink: Sink,
    flasher: Option<Arc<dyn FlashRunner>>,
    opts: BridgeOptions,
    hid: Box<dyn HidBackend>,
    ports: Box<dyn PortLister>,
    opener: Box<dyn LinkOpener>,
    host: Box<dyn InputHost>,
    msg_tx: Sender<Msg>,
    /// Only for a supervisor driven by hand ([`Supervisor::new`]): the flash worker's messages.
    inbox: Option<Receiver<Msg>>,
    shared: Arc<BridgeShared>,

    settings: Settings,
    running: bool,
    error: Option<String>,
    ends: Option<SupervisorEnds>,
    ui_visible: bool,
    raw_report: bool,
    ping_sent: Option<bool>,
    priority_logged: bool,

    // devices
    pad: Option<PadSlot>,
    pad_hint: Option<String>,
    candidates: Candidates,
    next_pad_search: f64,
    next_link_search: f64,
    rescan_until: f64,
    /// A device list refresh is due at this time (set by a hot-plug event while a pad streams).
    refresh_at: Option<f64>,
    pad_waiting_logged: bool,
    last_pad_error: Option<String>,
    last_link_note: Option<String>,
    link: Option<LinkSlot>,
    link_problem: Option<LinkProblem>,
    firmware: Option<String>,
    identity: Identity,
    pairing: Pairing,
    cfg: ConfigTrack,
    flashing: bool,
    /// espflash is reading the chip: the port is released.
    detecting: bool,

    // telemetry
    stats: LatencyStats,
    /// Bad writes of the links closed so far, and the total at the last reset of the statistics.
    bad_closed: u64,
    bad_offset: u64,
    latency_start: f64,
    last_latency: f64,
    next_latency: f64,
    last_reports: u64,
    last_keepalives: u64,
    last_dropped: u64,
    last_stale: u64,
    pad_hz: f64,
    summary_cap: usize,
    next_live: f64,
    pending_log: Vec<LogLine>,
    next_log_flush: f64,
    last_published: Option<BridgeState>,
}

fn unix_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

impl Supervisor {
    fn build(
        settings: Settings,
        sink: Sink,
        flasher: Option<Arc<dyn FlashRunner>>,
        opts: BridgeOptions,
        deps: BridgeDeps,
        msg_tx: Sender<Msg>,
        shared: Arc<BridgeShared>,
    ) -> Supervisor {
        let now = deps.clock.now();
        let state = BridgeState::stopped(&settings);
        *shared.state.lock().unwrap_or_else(|e| e.into_inner()) = state;
        Supervisor {
            clock: deps.clock,
            sink,
            flasher,
            opts,
            hid: deps.hid,
            ports: deps.ports,
            opener: deps.links,
            host: deps.host,
            msg_tx,
            inbox: None,
            shared,
            settings,
            running: false,
            error: None,
            ends: None,
            ui_visible: false,
            raw_report: false,
            ping_sent: None,
            priority_logged: false,
            pad: None,
            pad_hint: None,
            candidates: Candidates::default(),
            next_pad_search: now,
            next_link_search: now,
            rescan_until: f64::NEG_INFINITY,
            refresh_at: None,
            pad_waiting_logged: false,
            last_pad_error: None,
            last_link_note: None,
            link: None,
            link_problem: None,
            firmware: None,
            identity: Identity::default(),
            pairing: Pairing::new(opts.pair_retry),
            cfg: ConfigTrack::default(),
            flashing: false,
            detecting: false,
            stats: LatencyStats::new(),
            bad_closed: 0,
            bad_offset: 0,
            latency_start: now,
            last_latency: now,
            next_latency: now + 1.0,
            last_reports: 0,
            last_keepalives: 0,
            last_dropped: 0,
            last_stale: 0,
            pad_hz: 0.0,
            summary_cap: SUMMARY_CAP,
            next_live: now,
            pending_log: Vec::new(),
            next_log_flush: now,
            last_published: None,
        }
    }

    /// A supervisor for tests and for [`Bridge::spawn_with`]: the caller drives it with
    /// [`handle`](Self::handle) and [`tick`](Self::tick).
    pub fn new(
        settings: Settings,
        sink: Sink,
        flasher: Option<Arc<dyn FlashRunner>>,
        opts: BridgeOptions,
        deps: BridgeDeps,
    ) -> Supervisor {
        let (tx, rx) = unbounded();
        let shared = Arc::new(BridgeShared {
            state: Mutex::new(BridgeState::stopped(&settings)),
            log: Mutex::new(VecDeque::new()),
        });
        let mut sup = Supervisor::build(settings, sink, flasher, opts, deps, tx, shared);
        sup.inbox = Some(rx);
        sup
    }

    // ------------------------------------------------------------- queries

    /// The state as it would be published now.
    pub fn state(&self) -> BridgeState {
        self.build_state()
    }

    /// The last [`LOG_RING`] log lines.
    pub fn log_lines(&self) -> Vec<LogLine> {
        self.shared
            .log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The most measured values the summary keeps before it starts over (default [`SUMMARY_CAP`]);
    /// tests lower it.
    pub fn set_summary_cap(&mut self, cap: usize) {
        self.summary_cap = cap;
    }

    pub fn latency_stats(&self) -> &LatencyStats {
        &self.stats
    }

    /// `format_summary` of everything since the start or the last reset (a copy: the running second is
    /// not taken away from the next line).
    pub fn latency_summary(&self) -> Vec<String> {
        let mut s = self.stats.clone();
        s.take();
        format_summary(&s, (self.clock.now() - self.latency_start).max(0.0))
    }

    /// Devices as the page lists them: enumerates now.
    pub fn list_devices(&mut self) -> Candidates {
        self.refresh_candidates();
        self.candidates.clone()
    }

    // ------------------------------------------------------------- logging

    fn push_log(&mut self, source: LogSource, text: String) {
        let line = LogLine {
            t: unix_ms(),
            source,
            text,
        };
        {
            let mut ring = self.shared.log.lock().unwrap_or_else(|e| e.into_inner());
            if ring.len() >= LOG_RING {
                ring.pop_front();
            }
            ring.push_back(line.clone());
        }
        self.pending_log.push(line);
    }

    fn log(&mut self, text: impl Into<String>) {
        let text = text.into();
        tracing::info!(target: "bridge", "{text}");
        self.push_log(LogSource::App, text);
    }

    fn log_esp(&mut self, text: String) {
        tracing::info!(target: "esp32", "[esp32] {text}");
        self.push_log(LogSource::Esp32, text);
    }

    fn emit(&self, event: BridgeEvent) {
        (self.sink)(event);
    }

    // ------------------------------------------------------------ commands

    /// One command from the shell. `true` after [`Command::Shutdown`]: the thread should end.
    pub fn handle(&mut self, cmd: Command) -> bool {
        let now = self.clock.now();
        match cmd {
            Command::Start => self.start(now),
            Command::Stop => {
                if self.flashing {
                    self.log("bridge: stop ignored while the firmware is being flashed");
                } else if self.detecting {
                    self.log("bridge: stop ignored while the board is being read");
                } else {
                    self.stop();
                }
            }
            Command::Pair => {
                if !self.running {
                    self.start(now);
                }
                if self.running {
                    let lines = self.pairing.start(now);
                    for l in lines {
                        self.log(l);
                    }
                }
            }
            Command::CancelPair => self.pairing.cancel(),
            Command::RequestStatus => self.send_frame(&encode_command(CMD_STATUS)),
            Command::ApplySettings(s) => self.apply_settings(*s, now),
            Command::ResetEspConfig => self.reset_esp_config(),
            Command::SelectPort(p) => self.select_port(p, now),
            Command::SelectPad(p) => self.select_pad(p, now),
            Command::SelectBoard(b) => self.select_board(b),
            Command::DetectBoard => self.start_detect(),
            Command::DevicesChanged => {
                self.rescan_until = now + RESCAN_WINDOW;
                self.next_pad_search = now;
                self.next_link_search = now;
                // A pad that is already streaming needs no search, but the lists change. One look for a
                // whole burst of notifications (a plug-in raises several), a moment after the first.
                if self.running && self.pad.is_some() && self.refresh_at.is_none() {
                    self.refresh_at = Some(now + 0.2);
                }
            }
            Command::UiVisible(v) => {
                self.ui_visible = v;
                self.next_live = now;
                self.update_ping();
            }
            Command::SetRawReport(on) => self.raw_report = on,
            Command::ResetLatency => self.reset_latency(now),
            Command::Flash(job) => self.start_flash(job),
            Command::Shutdown => {
                self.shutdown();
                return true;
            }
        }
        false
    }

    fn handle_msg(&mut self, msg: Msg) -> bool {
        match msg {
            Msg::Cmd(c) => return self.handle(c),
            Msg::Summary(reply) => {
                let _ = reply.send(self.latency_summary());
            }
            Msg::ListDevices(reply) => {
                let _ = reply.send(self.list_devices());
            }
            Msg::FlashProgress(p) => self.emit(BridgeEvent::Flash(p)),
            Msg::FlashDone(r) => self.flash_done(r),
            Msg::DetectDone(port, r) => self.detect_done(port, r),
        }
        false
    }

    fn start(&mut self, now: f64) {
        if self.running || self.flashing {
            return;
        }
        if self.detecting {
            self.log("bridge: start ignored while the board is being read");
            return;
        }
        self.error = None;
        match self.host.start() {
            Ok((ends, lines)) => {
                self.ends = Some(ends);
                self.running = true;
                self.priority_logged = false;
                self.ping_sent = None;
                self.log("bridge: start");
                for l in lines {
                    self.log(l);
                }
                self.log("HID backend: hidapi");
                if self.opts.latency_text {
                    self.emit(BridgeEvent::LatencyLine(header()));
                }
                let conv = self.settings.conv_settings();
                self.send_ctl(InputCtl::Conv(conv));
                self.update_ping();
                self.next_pad_search = now;
                self.next_link_search = now;
                self.latency_start = now;
                self.last_latency = now;
                self.next_latency = now + 1.0;
                self.last_reports = 0;
                self.last_keepalives = 0;
                self.last_dropped = 0;
                self.last_stale = 0;
            }
            Err(e) => self.fail(e),
        }
    }

    /// Release the pad and the port; keep the statistics (the page can still copy the summary).
    fn stop(&mut self) {
        if !self.running && self.ends.is_none() {
            return;
        }
        self.log("bridge: stop");
        self.teardown_devices();
        self.running = false;
        self.pairing.cancel();
        self.link_problem = None;
        self.pad_hint = None;
        self.ping_sent = None;
    }

    /// Stop the input thread (the pad's motors go to zero, the pad closes), close the link and join its RX
    /// thread. Idempotent.
    fn teardown_devices(&mut self) {
        self.close_link();
        if let Some(ends) = self.ends.as_mut() {
            let _ = ends.send(InputCtl::Stop);
            ends.shared().request_stop();
        }
        self.host.stop();
        self.ends = None;
        self.pad = None;
        self.cfg = ConfigTrack::default();
    }

    /// End everything: devices released, threads joined. The supervisor can be dropped afterwards.
    pub fn shutdown(&mut self) {
        let now = self.clock.now();
        if self.running || self.ends.is_some() {
            self.log("bridge: shutdown");
        }
        self.teardown_devices();
        self.running = false;
        self.publish_state();
        self.flush_log(now, true);
    }

    fn fail(&mut self, message: String) {
        tracing::error!(target: "bridge", "{message}");
        self.push_log(LogSource::App, format!("error: {message}"));
        self.teardown_devices();
        self.running = false;
        self.error = Some(message);
    }

    // ----------------------------------------------------------- settings

    fn apply_settings(&mut self, new: Settings, now: f64) {
        let old = std::mem::replace(&mut self.settings, new);
        self.send_ctl(InputCtl::Conv(self.settings.conv_settings()));
        self.update_ping();
        // CONFIG: send what changed; a key that went back to "firmware default" needs a reset first.
        if self.link.as_ref().is_some_and(|l| l.ready && !l.null) {
            let removed = old.esp.keys().any(|k| !self.settings.esp.contains_key(k));
            let frames: Vec<(u8, u16)> = if removed {
                std::iter::once((CFG_RESET, 0))
                    .chain(self.settings.config_frames())
                    .collect()
            } else {
                self.settings
                    .config_frames()
                    .into_iter()
                    .filter(|(id, v)| {
                        procon_protocol::key_by_id(*id).and_then(|k| old.esp_value(k.name))
                            != Some(*v)
                    })
                    .collect()
            };
            if !frames.is_empty() {
                self.send_config(frames, now);
            }
        }
        // A changed device choice takes effect now.
        if old.devices.port != self.settings.devices.port {
            self.reselect_port(now);
        }
        if old.devices.pad != self.settings.devices.pad
            || old.devices.vidpid != self.settings.devices.vidpid
            || old.devices.format != self.settings.devices.format
        {
            self.reselect_pad(now);
        }
    }

    fn reset_esp_config(&mut self) {
        let now = self.clock.now();
        self.settings.clear_esp();
        self.emit(BridgeEvent::Settings(Box::new(self.settings.clone())));
        if self.link.as_ref().is_some_and(|l| l.ready && !l.null) {
            self.send_config(vec![(CFG_RESET, 0)], now);
        }
    }

    fn select_port(&mut self, port: Option<String>, now: f64) {
        // What was learned of the board on another port says nothing about this one.
        if port.as_ref().is_some_and(|p| {
            self.identity
                .port
                .as_ref()
                .is_some_and(|known| !known.eq_ignore_ascii_case(p))
        }) {
            self.identity = Identity::default();
            self.firmware = None;
        }
        self.settings.devices.port = port;
        self.emit(BridgeEvent::Settings(Box::new(self.settings.clone())));
        self.reselect_port(now);
    }

    /// The board override. The shell has checked the id against the registry; an id it let through that the
    /// registry does not offer is ignored (no override), as the settings loader does.
    fn select_board(&mut self, board: Option<String>) {
        self.settings.devices.board = board.filter(|id| board::is_offered(id));
        self.emit(BridgeEvent::Settings(Box::new(self.settings.clone())));
    }

    fn select_pad(&mut self, pad: Option<String>, now: f64) {
        self.settings.devices.pad = pad;
        self.emit(BridgeEvent::Settings(Box::new(self.settings.clone())));
        self.reselect_pad(now);
    }

    fn reselect_port(&mut self, now: f64) {
        let differs = self.link.as_ref().is_some_and(|l| {
            !l.null
                && self
                    .settings
                    .devices
                    .port
                    .as_ref()
                    .is_some_and(|p| !p.eq_ignore_ascii_case(&l.port.name))
        });
        if differs {
            self.close_link();
        }
        self.next_link_search = now;
        self.link_problem = None;
    }

    fn reselect_pad(&mut self, now: f64) {
        let differs = self
            .pad
            .as_ref()
            .zip(self.settings.devices.pad.as_ref())
            .is_some_and(|(p, want)| &p.path != want);
        let filter_changed =
            self.settings.devices.vidpid.is_some() || self.settings.devices.format.is_some();
        if differs || (filter_changed && self.pad.is_some()) {
            self.drop_pad();
        }
        self.next_pad_search = now;
    }

    fn drop_pad(&mut self) {
        if self.pad.take().is_some() {
            if let Some(ends) = self.ends.as_mut() {
                let _ = ends.hand_off(Handoff::DropPad);
            }
        }
    }

    // ------------------------------------------------------------- frames

    /// Queue a control message for the input thread; a full ring is logged (it means the thread is
    /// not running or stalled).
    fn send_ctl(&mut self, ctl: InputCtl) {
        let full = match self.ends.as_mut() {
            Some(ends) => ends.send(ctl).is_err(),
            None => false,
        };
        if full {
            self.log("the input thread did not take a control message (ring full)");
        }
    }

    fn send_frame(&mut self, frame: &[u8]) {
        if !self.link.as_ref().is_some_and(|l| !l.null) {
            return;
        }
        if let Some(ctl) = InputCtl::frame(frame) {
            self.send_ctl(ctl);
        }
    }

    fn update_ping(&mut self) {
        let want = self.running
            && !self.opts.no_serial
            && (self.ui_visible || self.settings.app.measure_in_background);
        if self.ends.is_some() && self.ping_sent != Some(want) {
            self.ping_sent = Some(want);
            self.send_ctl(InputCtl::Ping(want));
        }
    }

    fn send_config(&mut self, frames: Vec<(u8, u16)>, now: f64) {
        let Some(link) = self.link.as_ref() else {
            return;
        };
        let before = link.shared.cfg_replies.load(Ordering::Relaxed);
        for (key, value) in &frames {
            self.cfg.replies.retain(|(k, _)| k != key);
            self.send_frame(&encode_config(*key, *value));
        }
        // a reset answers for every key
        if frames.iter().any(|(k, _)| *k == CFG_RESET) {
            self.cfg.replies.clear();
        }
        self.cfg.sent = frames;
        self.cfg.replies_before = before;
        self.cfg.deadline = Some(now + CFG_REPLY_TIMEOUT);
    }

    // ------------------------------------------------------------- devices

    fn refresh_candidates(&mut self) {
        if let Ok(entries) = self.hid.enumerate() {
            self.apply_hid_entries(&entries);
        }
        if let Ok(ports) = self.ports.list() {
            self.apply_ports(&ports);
        }
    }

    fn apply_hid_entries(&mut self, entries: &[HidEntry]) {
        self.candidates.pads = pad_candidates(entries, self.settings.devices.vidpid);
        let hint = (self.candidates.pads.is_empty() && pc_mode_receiver_present(entries))
            .then(|| PC_MODE_HINT.to_string());
        if hint != self.pad_hint && self.pad.is_none() {
            if let Some(h) = &hint {
                self.log(h.clone());
            }
            self.pad_hint = hint;
        }
    }

    fn apply_ports(&mut self, ports: &[PortEntry]) {
        let mut list: Vec<PortInfo> = ports
            .iter()
            .filter(|p| {
                p.is_likely_esp()
                    || self
                        .settings
                        .devices
                        .port
                        .as_ref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&p.name))
            })
            .map(PortInfo::from)
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        self.candidates.ports = list;
    }

    fn search_period(&self, base: f64, now: f64) -> f64 {
        if now < self.rescan_until {
            RESCAN_POLL
        } else {
            base
        }
    }

    fn search_pad(&mut self, now: f64) {
        let entries = match self.hid.enumerate() {
            Ok(e) => e,
            Err(e) => {
                if self.last_pad_error.as_deref() != Some(e.as_str()) {
                    self.log(format!("HID enumeration failed: {e}"));
                    self.last_pad_error = Some(e);
                }
                self.next_pad_search = now + 5.0;
                return;
            }
        };
        self.last_pad_error = None;
        self.apply_hid_entries(&entries);
        if self.candidates.pads.is_empty() {
            if !self.pad_waiting_logged {
                self.pad_waiting_logged = true;
                let id = self
                    .settings
                    .devices
                    .vidpid
                    .map(|(v, p)| format!(" with VID:PID {v:04X}:{p:04X}"))
                    .unwrap_or_default();
                self.log(format!("waiting for a controller{id} ..."));
            }
            self.next_pad_search = now + self.search_period(PAD_POLL, now);
            return;
        }
        let opts = PadOpenOptions {
            vidpid: self.settings.devices.vidpid,
            format: self.settings.devices.format,
            prefer_path: self.settings.devices.pad.clone(),
            conv: self.settings.conv_settings(),
        };
        match open_pad(self.hid.as_mut(), &*self.clock, &opts) {
            Ok(opened) => {
                for line in opened.lines() {
                    self.log(line);
                }
                let slot = PadSlot {
                    path: opened.entry.path.clone(),
                    name: opened.name.clone(),
                    vid: opened.entry.vid,
                    pid: opened.entry.pid,
                    layout: opened.info.format,
                    bluetooth: opened.info.bluetooth,
                    calibrated: opened.info.calibrated,
                    has_motors: opened.info.has_motors,
                };
                let handed = match self.ends.as_mut() {
                    Some(ends) => ends
                        .hand_off(Handoff::Pad(opened.port, opened.setup))
                        .is_ok(),
                    None => false,
                };
                if handed {
                    self.pad = Some(slot);
                    self.pad_hint = None;
                    self.pad_waiting_logged = false;
                } else {
                    self.log("the input thread did not take the controller (hand-off ring full)");
                    self.next_pad_search = now + 1.0;
                }
            }
            Err(PadOpenError::CannotOpen { last_error, .. }) => {
                if self.pad_hint.as_deref() != Some(CANNOT_OPEN_HINT) {
                    self.log(format!("{CANNOT_OPEN_HINT} ({last_error})"));
                    self.pad_hint = Some(CANNOT_OPEN_HINT.to_string());
                }
                self.next_pad_search = now + self.search_period(PAD_POLL, now);
            }
            Err(e) => {
                self.log(e.to_string());
                self.next_pad_search = now + self.search_period(PAD_POLL, now);
            }
        }
    }

    fn note_link(&mut self, key: &str, text: String) {
        if self.last_link_note.as_deref() != Some(key) {
            self.last_link_note = Some(key.to_string());
            self.log(text);
        }
    }

    fn search_link(&mut self, now: f64) {
        if self.opts.no_serial {
            self.attach_null_link(now);
            return;
        }
        let ports = match self.ports.list() {
            Ok(p) => p,
            Err(e) => {
                self.note_link("list-error", format!("cannot list serial ports: {e}"));
                self.next_link_search = now + LINK_POLL;
                return;
            }
        };
        self.apply_ports(&ports);
        let next = now + self.search_period(LINK_POLL, now);
        let chosen = match choose_port(&self.settings.devices, &ports) {
            PortChoice::Chosen(p) => p.clone(),
            PortChoice::Missing(name) => {
                self.note_link(
                    &format!("missing:{name}"),
                    format!("the selected port {name} is not plugged in"),
                );
                self.next_link_search = next;
                return;
            }
            PortChoice::Ambiguous(c) => {
                let names: Vec<&str> = c.iter().map(|p| p.name.as_str()).collect();
                let key = format!("ambiguous:{}", names.join(","));
                self.note_link(
                    &key,
                    format!(
                        "several USB-serial ports could be the ESP32 ({}): pick one under \
                         Settings > Devices",
                        names.join(", ")
                    ),
                );
                self.next_link_search = next;
                return;
            }
            PortChoice::None => {
                self.note_link(
                    "none",
                    "no ESP32 found: plug in the board (CP2102 or CH340 USB-serial)".to_string(),
                );
                self.next_link_search = next;
                return;
            }
        };
        match self.opener.open(&chosen.name) {
            Ok(opened) => {
                self.last_link_note = None;
                self.attach_link(opened, chosen, now);
            }
            Err(OpenError::PortBusy { port }) => {
                let message = format!(
                    "{port} is used by another program (the Python bridge, a PlatformIO or Arduino \
                     serial monitor, a flasher): close it and the bridge connects by itself"
                );
                self.link_problem = Some(LinkProblem {
                    kind: LinkProblemKind::PortBusy,
                    message: message.clone(),
                });
                self.note_link(
                    &format!("busy:{port}"),
                    format!("cannot open {port}: {message}"),
                );
                self.next_link_search = now + self.search_period(LINK_POLL, now);
            }
            Err(e) => {
                self.link_problem = Some(LinkProblem {
                    kind: LinkProblemKind::Lost,
                    message: e.to_string(),
                });
                self.note_link(&format!("open:{e}"), format!("{e}; retrying"));
                self.next_link_search = next;
            }
        }
    }

    fn attach_null_link(&mut self, now: f64) {
        let shared = Arc::new(LinkShared::new(now));
        let handed = match self.ends.as_mut() {
            Some(ends) => ends
                .hand_off(Handoff::Link(Box::new(Null), Arc::clone(&shared)))
                .is_ok(),
            None => false,
        };
        if !handed {
            self.next_link_search = now + 1.0;
            return;
        }
        self.log("no serial port: INPUT frames are encoded and dropped (--no-serial)");
        self.link = Some(LinkSlot::new(
            PortEntry {
                name: "(no serial)".to_string(),
                vid: None,
                pid: None,
                serial: None,
                manufacturer: None,
                product: None,
            },
            true,
            shared,
            Arc::new(LinkCounters::new()),
            now,
        ));
    }

    fn attach_link(&mut self, opened: crate::link::OpenedLink, port: PortEntry, now: f64) {
        let crate::link::OpenedLink {
            writer,
            reader,
            closer,
            counters,
        } = opened;
        let shared = Arc::new(LinkShared::new(now));
        let (rx, events) = match spawn_rx(
            reader,
            Arc::clone(&shared),
            Arc::clone(&self.clock),
            closer.flag(),
        ) {
            Ok(r) => r,
            Err(e) => {
                closer.close();
                self.log(format!("cannot start the serial receive thread: {e}"));
                self.next_link_search = now + LINK_POLL;
                return;
            }
        };
        let handed = match self.ends.as_mut() {
            Some(ends) => ends
                .hand_off(Handoff::Link(writer, Arc::clone(&shared)))
                .is_ok(),
            None => false,
        };
        if !handed {
            closer.close();
            rx.join();
            self.log("the input thread did not take the serial link (hand-off ring full)");
            self.next_link_search = now + 1.0;
            return;
        }
        self.log(format!(
            "serial: {} open at {} baud",
            port.name,
            procon_protocol::BAUD
        ));
        self.link_problem = None;
        self.cfg = ConfigTrack::default();
        // What was learned of a board on another port says nothing about this one.
        if self
            .identity
            .port
            .as_ref()
            .is_none_or(|known| !known.eq_ignore_ascii_case(&port.name))
        {
            self.identity = Identity {
                port: Some(port.name.clone()),
                ..Identity::default()
            };
            self.firmware = None;
        }
        // A new link asks again: the board behind a port can be another one (unplugged, replugged, reflashed).
        self.identity.info = None;
        let mut slot = LinkSlot::new(port, false, shared, counters, now);
        slot.closer = Some(closer);
        slot.rx = Some(rx);
        slot.rx_events = Some(events);
        // the first request goes out below (Python `_wait_link` always sends one after the open)
        slot.next_ask = now + crate::pairing::PAIR_RESEND;
        self.link = Some(slot);
        self.send_frame(&encode_command(CMD_STATUS));
    }

    /// Close the link: wake and join the RX thread, make the input thread let go of the write half.
    fn close_link(&mut self) {
        let Some(mut link) = self.link.take() else {
            return;
        };
        if let Some(c) = &link.closer {
            c.close();
        }
        if let Some(ends) = self.ends.as_mut() {
            let _ = ends.hand_off(Handoff::DropLink);
        }
        if let Some(rx) = link.rx.take() {
            if !rx.join() {
                self.log("the serial receive thread did not end after the port was closed");
            }
        }
        self.bad_closed += link.counters.bad_writes();
        self.stats.bad_writes = self.bad_closed.saturating_sub(self.bad_offset);
        // The input thread drops the write half at the top of its loop; wait (bounded) so that the OS
        // handle really is closed when this returns (a flash opens the port next).
        let start = Instant::now();
        while self
            .ends
            .as_ref()
            .is_some_and(|e| e.shared().link_present())
            && start.elapsed() < RELEASE_WAIT
        {
            self.host.sync();
        }
        if self
            .ends
            .as_ref()
            .is_some_and(|e| e.shared().link_present())
        {
            self.log("the input thread did not release the serial port in time");
        }
        self.pairing_link_lost();
        self.cfg = ConfigTrack::default();
    }

    fn pairing_link_lost(&mut self) {
        for l in self.pairing.link_lost() {
            self.log(l);
        }
    }

    /// The link failed: close it and look again soon.
    fn on_link_lost(&mut self, why: &str, now: f64) {
        let port = self
            .link
            .as_ref()
            .map(|l| l.port.name.clone())
            .unwrap_or_default();
        self.close_link();
        self.link_problem = Some(LinkProblem {
            kind: LinkProblemKind::Lost,
            message: why.to_string(),
        });
        self.log(format!("{why}; reconnecting to {port}"));
        self.next_link_search = now + 0.5;
        self.last_link_note = None;
    }

    fn on_pad_lost(&mut self, why: &str, now: f64) {
        if self.pad.take().is_some() {
            self.log(format!(
                "controller lost ({why}); waiting for it to come back"
            ));
        }
        self.pad_waiting_logged = true;
        self.next_pad_search = now;
    }

    // ----------------------------------------------------------------- tick

    /// Housekeeping, called about every 33 ms and after every command: drains the rings, advances the
    /// link and pairing state, searches for missing devices, emits telemetry.
    pub fn tick(&mut self) {
        if let Some(inbox) = self.inbox.take() {
            while let Ok(m) = inbox.try_recv() {
                self.handle_msg(m);
            }
            self.inbox = Some(inbox);
        }
        let now = self.clock.now();
        self.drain_input(now);
        self.drain_rx(now);
        self.link_logic(now);
        if self.refresh_at.is_some_and(|at| now >= at) {
            self.refresh_at = None;
            if self.running {
                self.refresh_candidates();
            }
        }
        if self.running && !self.flashing {
            if self.pad.is_none() && now >= self.next_pad_search {
                self.search_pad(now);
            }
            // The port stays released while espflash reads the chip.
            if self.link.is_none() && !self.detecting && now >= self.next_link_search {
                self.search_link(now);
            }
        }
        self.telemetry(now);
        self.publish_state();
        self.flush_log(now, false);
    }

    fn drain_input(&mut self, now: f64) {
        let mut events: Vec<PumpEvent> = Vec::new();
        let mut priority = None;
        let mut dropped = 0;
        let mut stale = 0;
        if let Some(ends) = self.ends.as_mut() {
            ends.drain_events(|e| events.push(e));
            let stats = &mut self.stats;
            ends.drain_samples(|s| stats.record_report(s.interval_opt(), s.proc));
            let counters = ends.shared().counters();
            priority = ends.shared().priority();
            dropped = counters.samples_dropped;
            stale = counters.stale_dropped;
        }
        if stale > self.last_stale {
            let n = stale - self.last_stale;
            self.last_stale = stale;
            self.log(format!(
                "dropped {n} reports Windows had queued before the first read: only the newest is sent"
            ));
        }
        if !self.priority_logged {
            if let Some(p) = priority {
                self.priority_logged = true;
                self.log(format!("priority: {p}"));
            }
        }
        if dropped > self.last_dropped {
            let n = dropped - self.last_dropped;
            self.last_dropped = dropped;
            self.log(format!(
                "{n} timing samples were dropped (the supervisor fell behind)"
            ));
        }
        for e in events {
            match e {
                PumpEvent::PadLost(why) => self.on_pad_lost(&why, now),
                PumpEvent::LinkLost(why) => self.on_link_lost(&why, now),
                PumpEvent::NotParsing {
                    format,
                    first_byte,
                    len,
                } => self.log(format!(
                    "warning: reports are not parsing as {format} (first byte 0x{first_byte:02X}, \
                     {len} bytes). Check the report layout under Settings > Devices (the raw report \
                     view shows the bytes)."
                )),
                PumpEvent::NoReports => self.log("no reports from the controller yet"),
                PumpEvent::RumbleFailed(why) => {
                    self.log(format!("rumble output failed ({why}); rumble disabled"));
                }
                PumpEvent::Exited { panic } => {
                    if let Some(p) = panic {
                        self.fail(format!("the input thread panicked: {p}"));
                    } else if self.running && self.ends.is_some() {
                        self.fail("the input thread ended unexpectedly".to_string());
                    }
                }
            }
        }
    }

    fn drain_rx(&mut self, now: f64) {
        let mut events: Vec<RxEvent> = Vec::new();
        if let Some(link) = self.link.as_mut() {
            if let Some(c) = link.rx_events.as_mut() {
                while let Ok(e) = c.pop() {
                    events.push(e);
                }
            }
        }
        for e in events {
            match e {
                RxEvent::Rtt(r) => self.stats.record_rtt(r),
                RxEvent::Stats(s) => {
                    self.stats.record_esp(s, now);
                    if let Some(l) = self.link.as_mut() {
                        l.outdated = false;
                    }
                }
                RxEvent::BadStatsLen(len) => {
                    if self.link.as_ref().is_some_and(|l| !l.outdated) {
                        self.log(format!(
                            "warning: STATS frame of {len} bytes ignored (expected {}): reflash \
                             the firmware, it is older than this app",
                            procon_protocol::STATS_LEN
                        ));
                    }
                    if let Some(l) = self.link.as_mut() {
                        l.outdated = true;
                    }
                }
                RxEvent::Status { state, leds } => {
                    // A first boot reported no BD address; Bluetooth has started once the Switch side is past
                    // idle and pairing: ask again now instead of waiting for the timer.
                    if state >= 2 {
                        if let Some(l) = self.link.as_mut() {
                            if l.info_recheck.is_some() {
                                l.info_recheck = Some(now);
                            }
                        }
                    }
                    let changed = self.link.as_mut().is_some_and(|l| {
                        l.last_status.replace((state, leds)) != Some((state, leds))
                    });
                    if changed {
                        self.log_esp(format!(
                            "state: {}   player LEDs [{}] (0x{:02X})",
                            STATUS_NAMES
                                .get(usize::from(state))
                                .map_or_else(|| format!("unknown({state})"), |s| (*s).to_string()),
                            format_leds(leds),
                            leds
                        ));
                    }
                }
                RxEvent::Log { len, text } => {
                    let s = String::from_utf8_lossy(&text[..usize::from(len)]).into_owned();
                    if let Some((key, reply)) = parse_cfg_reply(&s) {
                        self.cfg.replies.retain(|(k, _)| *k != key);
                        self.cfg.replies.push((key, reply));
                    }
                    // A legacy firmware answers each COMMAND 0x03 with this line: the app asked for it, the
                    // user did not (V2-DESIGN 4.3).
                    let asked_for = s == LEGACY_UNKNOWN_COMMAND
                        && self
                            .link
                            .as_ref()
                            .is_some_and(|l| l.info_sent > 0 && !l.info_got);
                    if !asked_for {
                        self.log_esp(s);
                    }
                }
                RxEvent::Info(e) => self.on_info(&e, now),
                RxEvent::BadInfo(len) => {
                    if let Some(l) = self.link.as_mut() {
                        if !l.bad_info_logged {
                            l.bad_info_logged = true;
                            self.log(format!(
                                "warning: INFO frame of {len} bytes ignored: it does not parse"
                            ));
                        }
                    }
                }
                RxEvent::Boot {
                    version_len,
                    version,
                } => {
                    let v =
                        String::from_utf8_lossy(&version[..usize::from(version_len)]).into_owned();
                    self.firmware = Some(v);
                }
                RxEvent::Rumble(_) => {}
            }
        }
    }

    fn link_logic(&mut self, now: f64) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        if link.null {
            return;
        }
        // A failed or vanished RX thread is a lost link.
        let rx_gone = link.rx.as_ref().is_some_and(|r| r.is_finished());
        if link.shared.has_error() || rx_gone {
            let why = link
                .rx
                .as_ref()
                .and_then(|r| r.panic_message())
                .map(|p| format!("the serial receive thread panicked: {p}"))
                .unwrap_or_else(|| "serial error reported by the receive thread".to_string());
            self.on_link_lost(&why, now);
            return;
        }
        let status = link.shared.status();
        // write failures
        let bad = link.counters.bad_writes();
        let mut note_write_fail = None;
        if bad > link.bad_seen {
            note_write_fail = Some(bad - link.bad_seen);
            link.bad_seen = bad;
            link.write_fail_until = now + WRITE_FAIL_HOLD;
        }
        let write_fail_until = link.write_fail_until;
        let stuck = link.counters.stuck_writes();
        self.stats.bad_writes = (self.bad_closed + bad).saturating_sub(self.bad_offset);
        if let Some(n) = note_write_fail {
            if self.link_problem.is_none()
                || self
                    .link_problem
                    .as_ref()
                    .is_some_and(|p| p.kind == LinkProblemKind::WriteFails)
            {
                self.link_problem = Some(LinkProblem {
                    kind: LinkProblemKind::WriteFails,
                    message: format!(
                        "{n} serial write(s) failed ({stuck} stuck in the driver): those INPUT frames never reached the ESP32"
                    ),
                });
            }
        } else if now > write_fail_until
            && self
                .link_problem
                .as_ref()
                .is_some_and(|p| p.kind == LinkProblemKind::WriteFails)
        {
            self.link_problem = None;
        }

        // first STATUS
        let link = self.link.as_mut().expect("link checked above");
        if !link.ready {
            if status.is_some() {
                link.ready = true;
                // The firmware runs: ask what it is (COMMAND 0x03), unless its boot INFO came first.
                link.info_next = now;
                let port = link.port.clone();
                let opened_at = link.opened_at;
                if self
                    .link_problem
                    .as_ref()
                    .is_some_and(|p| p.kind == LinkProblemKind::NoFirmwareAnswer)
                {
                    self.link_problem = None;
                }
                self.log(format!(
                    "ESP32 answers on {} ({:.1} s after opening)",
                    port.name,
                    now - opened_at
                ));
                self.remember_port(&port);
                let frames = self.settings.config_frames();
                if !frames.is_empty() {
                    self.send_config(frames, now);
                }
                for l in self.pairing.link_ready(now) {
                    self.log(l);
                }
            } else {
                let waited = now - link.opened_at;
                if now >= link.next_ask {
                    link.next_ask = now
                        + if waited < NO_FIRMWARE_AFTER {
                            crate::pairing::PAIR_RESEND
                        } else {
                            NO_FIRMWARE_RETRY
                        };
                    self.send_frame(&encode_command(CMD_STATUS));
                }
                if waited >= NO_FIRMWARE_AFTER
                    && !self
                        .link_problem
                        .as_ref()
                        .is_some_and(|p| p.kind == LinkProblemKind::NoFirmwareAnswer)
                {
                    let port = self
                        .link
                        .as_ref()
                        .map(|l| l.port.name.clone())
                        .unwrap_or_default();
                    let message = format!(
                        "a USB-serial chip answers on {port}, but no bridge firmware: flash it?"
                    );
                    self.link_problem = Some(LinkProblem {
                        kind: LinkProblemKind::NoFirmwareAnswer,
                        message: message.clone(),
                    });
                    self.log(message);
                }
            }
        }

        self.info_logic(now);

        // pairing
        if self.pairing.active() {
            let mut actions = Vec::new();
            let lines = self.pairing.poll(now, status, &mut actions);
            for l in lines {
                self.log(l);
            }
            for a in actions {
                match a {
                    PairAction::AskStatus => self.send_frame(&encode_command(CMD_STATUS)),
                    PairAction::SendPair => self.send_frame(&encode_command(CMD_PAIR)),
                }
            }
        } else if self.pairing.view().step != crate::pairing::PairStep::Idle {
            // Done / Failed screens follow the board or stay until the next attempt
            let mut actions = Vec::new();
            let lines = self.pairing.poll(now, status, &mut actions);
            for l in lines {
                self.log(l);
            }
        }

        // CONFIG replies
        if let Some(deadline) = self.cfg.deadline {
            let all = self
                .cfg
                .sent
                .iter()
                .all(|(k, _)| self.cfg.replies.iter().any(|(r, _)| r == k));
            if all || now >= deadline {
                self.cfg.deadline = None;
                let sent = std::mem::take(&mut self.cfg.sent);
                let mut got = 0;
                for (k, _) in &sent {
                    if self.cfg.replies.iter().any(|(r, _)| r == k) {
                        got += 1;
                    } else {
                        self.cfg.replies.push((*k, ConfigReply::NoReply));
                    }
                }
                self.log(format!(
                    "CONFIG: {} frame(s) sent, {} `cfg` repl{}{}",
                    sent.len(),
                    got,
                    if got == 1 { "y" } else { "ies" },
                    if got >= sent.len() {
                        ""
                    } else {
                        " (firmware too old, or the reply was lost)"
                    }
                ));
            }
        }
    }

    /// Remember the port the board answered on (`devices.last_port`), once per change.
    fn remember_port(&mut self, port: &PortEntry) {
        let id = port.port_id();
        if self.settings.devices.last_port.as_ref() != Some(&id) {
            self.settings.devices.last_port = Some(id);
            self.emit(BridgeEvent::Settings(Box::new(self.settings.clone())));
        }
    }

    // ------------------------------------------------------------------ INFO

    /// Ask the firmware what it is, and decide it is a legacy firmware when nobody answers: three COMMAND 0x03
    /// frames 0.5 s apart from the first STATUS, then the verdict at 1.5 s (V2-DESIGN 4.3). A link whose
    /// firmware answered is asked again only for an all-zero BD address (a first boot).
    fn info_logic(&mut self, now: f64) {
        enum Act {
            Nothing,
            Ask,
            Legacy,
        }
        let Some(link) = self.link.as_mut() else {
            return;
        };
        if link.null || !link.ready {
            return;
        }
        let act = if link.info_got {
            if link.info_recheck.is_some_and(|at| now >= at) {
                link.info_recheck = None; // the answer schedules the next one
                link.info_rechecks += 1;
                Act::Ask
            } else {
                Act::Nothing
            }
        } else if link.info_legacy || now < link.info_next {
            Act::Nothing
        } else if link.info_sent < INFO_REQUESTS {
            link.info_sent += 1;
            link.info_next = now + INFO_RESEND;
            Act::Ask
        } else {
            link.info_legacy = true;
            Act::Legacy
        };
        match act {
            Act::Nothing => {}
            Act::Ask => self.send_frame(&encode_command(CMD_INFO)),
            Act::Legacy => {
                self.identity.legacy = true;
                self.identity.info = None;
                self.log(
                    "firmware: no INFO answer, a legacy firmware (protocol 1); the board is assumed",
                );
            }
        }
    }

    /// An INFO frame: remember it, show the version, log what the firmware is once, and ask again later when
    /// the BD address is still zero.
    fn on_info(&mut self, e: &InfoEvent, now: f64) {
        let info = EspInfo::from_event(e);
        let Some(link) = self.link.as_mut() else {
            return;
        };
        let first = !link.info_got;
        link.info_got = true;
        link.info_legacy = false;
        link.info_recheck = (e.bd_addr == [0; 6] && link.info_rechecks < INFO_RECHECK.len())
            .then(|| now + INFO_RECHECK[link.info_rechecks]);
        self.identity.legacy = false;
        self.firmware = Some(info.version.clone());
        if first || self.identity.info.as_ref() != Some(&info) {
            let line = describe_info(&info);
            self.log(line);
        }
        self.identity.info = Some(info);
    }

    /// VID:PID of the USB-serial chip of the board: the open port's, else the one port the lists leave.
    fn usb_id(&self) -> Option<(u16, u16)> {
        if let Some(l) = self.link.as_ref().filter(|l| !l.null) {
            return l.port.vidpid();
        }
        let ports = &self.candidates.ports;
        let picked = match &self.settings.devices.port {
            Some(name) => ports.iter().find(|p| p.name.eq_ignore_ascii_case(name)),
            None => match ports.as_slice() {
                [only] => Some(only),
                _ => None,
            },
        };
        picked.and_then(|p| Some((p.vid?, p.pid?)))
    }

    /// The board the app works with now (override, INFO, detection, guess).
    fn board_choice(&self) -> Option<BoardChoice> {
        board::choose(&BoardInputs {
            override_id: self.settings.devices.board.as_deref(),
            info_board: self.identity.info.as_ref().map(|i| i.board_id.as_str()),
            detected: self.identity.detected.as_ref(),
            legacy: self.identity.legacy,
            usb: self.usb_id(),
        })
    }

    // ------------------------------------------------------------ telemetry

    fn telemetry(&mut self, now: f64) {
        if !self.running {
            return;
        }
        // live frames
        if self.ui_visible && self.pad.is_some() && now + LIVE_SLACK >= self.next_live {
            self.next_live = next_live_due(self.next_live, now);
            let raw = self.raw_report;
            let hz = self.pad_hz;
            if let Some(ends) = self.ends.as_mut() {
                let frame = LiveFrame::from_live(ends.live(), hz, raw);
                (self.sink)(BridgeEvent::Live(frame));
            }
        }
        // one latency second
        if now >= self.next_latency {
            let dt = now - self.last_latency;
            let t = now - self.latency_start;
            self.last_latency = now;
            self.next_latency += 1.0;
            if self.next_latency <= now {
                self.next_latency = now + 1.0; // fell behind: do not burst
            }
            let (reports, keepalives) = self
                .ends
                .as_ref()
                .map(|e| {
                    let c = e.shared().counters();
                    (c.reports, c.keepalives)
                })
                .unwrap_or((self.last_reports, self.last_keepalives));
            self.pad_hz = reports.saturating_sub(self.last_reports) as f64 / dt.max(1e-9);
            let ka = keepalives.saturating_sub(self.last_keepalives);
            self.stats.keepalives += ka;
            self.last_reports = reports;
            self.last_keepalives = keepalives;
            let w = self.stats.take();
            let esp = self.stats.fresh_esp(now).copied();
            let second = LatencySecond::from_window(t, dt, &w, esp.as_ref(), ka);
            if self.opts.latency_text {
                self.emit(BridgeEvent::LatencyLine(format_line(
                    t,
                    dt,
                    &w,
                    esp.as_ref(),
                )));
            }
            self.emit(BridgeEvent::Latency(second));
            let t = &self.stats.total;
            let held = t.intervals.len() + t.proc.len() + t.rtts.len() + self.stats.esp_all.len();
            if held > self.summary_cap {
                let n = t.proc.len();
                self.restart_statistics(now);
                self.log(format!(
                    "latency summary restarted after {n} reports (it keeps a bounded history)"
                ));
            }
        }
    }

    fn reset_latency(&mut self, now: f64) {
        self.restart_statistics(now);
        self.last_latency = now;
        self.next_latency = now + 1.0;
        if let Some(c) = self.ends.as_ref().map(|e| e.shared().counters()) {
            self.last_keepalives = c.keepalives;
            self.last_reports = c.reports;
        }
    }

    /// Start the statistics over (the page's "Reset", or the bounded summary reaching its cap). Bad
    /// writes counted so far belong to the old run.
    fn restart_statistics(&mut self, now: f64) {
        self.stats.reset();
        self.bad_offset =
            self.bad_closed + self.link.as_ref().map_or(0, |l| l.counters.bad_writes());
        self.latency_start = now;
    }

    fn flush_log(&mut self, now: f64, force: bool) {
        if self.pending_log.is_empty() || (!force && now < self.next_log_flush) {
            return;
        }
        self.next_log_flush = now + LOG_FLUSH;
        let batch = std::mem::take(&mut self.pending_log);
        self.emit(BridgeEvent::Log(batch));
    }

    // ---------------------------------------------------------------- state

    fn build_state(&self) -> BridgeState {
        let flashing = self.flashing;
        let phase = if flashing {
            Phase::Flashing
        } else if self.detecting {
            Phase::Detecting
        } else if self.error.is_some() {
            Phase::Error
        } else if !self.running {
            Phase::Stopped
        } else {
            match &self.link {
                None => Phase::Searching,
                Some(l) if !l.ready => Phase::LinkOpen,
                Some(_) if self.pad.is_some() => Phase::Streaming,
                Some(_) => Phase::Ready,
            }
        };
        let status = self
            .link
            .as_ref()
            .filter(|l| !l.null)
            .and_then(|l| l.shared.status())
            .map(|s: StatusSnapshot| SwitchStatus {
                state: s.state,
                leds: s.leds,
            });
        let esp = self.link.as_ref().filter(|l| !l.null).map(|l| {
            // What INFO said counts for this link only: after a flash the old answer is not the board's.
            let info = self.identity.info.clone().filter(|_| l.info_got);
            EspState {
                port: l.port.name.clone(),
                chip: "esp32".to_string(),
                status,
                firmware: self.firmware.clone(),
                firmware_outdated: l.outdated,
                protocol: match &info {
                    Some(i) => Some(i.protocol),
                    None => l.info_legacy.then_some(1),
                },
                info,
            }
        });
        let fresh = self.stats.fresh_esp(self.clock.now());
        let controller = self.pad.as_ref().map(|p| ControllerState {
            name: p.name.clone(),
            vid: p.vid,
            pid: p.pid,
            layout: p.layout,
            bus: PadBus::from_bluetooth(p.bluetooth),
            calibration: if p.calibrated {
                CalibrationSource::Device
            } else {
                CalibrationSource::Nominal
            },
            rumble: p.has_motors && !p.bluetooth && self.settings.mapping.rumble,
        });
        let priority = self
            .ends
            .as_ref()
            .and_then(|e| e.shared().priority())
            .map(|p| p.as_str());
        BridgeState {
            running: self.running,
            phase,
            priority,
            controller,
            controller_hint: if self.pad.is_none() {
                self.pad_hint.clone()
            } else {
                None
            },
            esp,
            link_problem: self.link_problem.clone(),
            pairing: self.pairing.view().clone(),
            config: config_entries(&self.settings, fresh, &self.cfg.replies),
            eff_gap_ms: fresh.map(|s| s.eff_gap_ms),
            candidates: self.candidates.clone(),
            error: self.error.clone(),
            board: self.board_choice(),
            detect: self
                .identity
                .detect
                .clone()
                .unwrap_or_else(DetectView::idle),
        }
    }

    fn publish_state(&mut self) {
        let state = self.build_state();
        if self.last_published.as_ref() == Some(&state) {
            return;
        }
        *self.shared.state.lock().unwrap_or_else(|e| e.into_inner()) = state.clone();
        self.last_published = Some(state.clone());
        self.emit(BridgeEvent::State(state));
    }

    // ---------------------------------------------------------------- flash

    fn start_flash(&mut self, job: FlashJob) {
        if self.flashing {
            self.log("a flash is already running");
            return;
        }
        if self.detecting {
            self.emit(BridgeEvent::Flash(FlashProgress::error(
                "the board is being read: try again in a few seconds",
            )));
            return;
        }
        let Some(runner) = self.flasher.clone() else {
            self.emit(BridgeEvent::Flash(FlashProgress::error(
                "this build cannot flash firmware",
            )));
            return;
        };
        let Some(port) = self.operation_port() else {
            self.emit(BridgeEvent::Flash(FlashProgress::error(
                "no ESP32 port found: plug in the board",
            )));
            return;
        };
        self.log(format!("flash: {} to {port}", job.description));
        // The input side stops writing and the port closes before the flasher opens it.
        self.close_link();
        self.flashing = true;
        self.pairing.cancel();
        let tx = self.msg_tx.clone();
        let spawned = thread::Builder::new()
            .name("flash-worker".to_string())
            .spawn(move || {
                let progress_tx = tx.clone();
                let result = catch_unwind(AssertUnwindSafe(|| {
                    runner.flash(&port, &job, &mut |p| {
                        let _ = progress_tx.send(Msg::FlashProgress(p));
                    })
                }));
                let result = match result {
                    Ok(r) => r,
                    Err(p) => Err(format!(
                        "the flash worker panicked: {}",
                        panic_text(p.as_ref())
                    )),
                };
                let _ = tx.send(Msg::FlashDone(result));
            });
        if let Err(e) = spawned {
            self.flashing = false;
            self.emit(BridgeEvent::Flash(FlashProgress::error(format!(
                "cannot start the flash worker: {e}"
            ))));
        }
    }

    /// The port a flash or a detection works on: the one the link has, else the one the settings and the list
    /// pick.
    fn operation_port(&mut self) -> Option<String> {
        if let Some(l) = self.link.as_ref().filter(|l| !l.null) {
            return Some(l.port.name.clone());
        }
        let ports = self.ports.list().ok()?;
        match choose_port(&self.settings.devices, &ports) {
            PortChoice::Chosen(p) => Some(p.name.clone()),
            _ => None,
        }
    }

    // --------------------------------------------------------------- detect

    /// "Detect board": release the port, read the chip with espflash on the worker thread (it resets the
    /// board once), then let the link search reopen the port. Only the page asks for it, or a flash that does
    /// not know the board yet: it is never started while streaming by itself.
    fn start_detect(&mut self) {
        if self.flashing || self.detecting {
            self.log("detect board: busy with the firmware or the chip already");
            return;
        }
        let Some(runner) = self.flasher.clone() else {
            self.identity.detect = Some(DetectView::failed(
                "this build cannot read the chip of the board",
            ));
            return;
        };
        let Some(port) = self.operation_port() else {
            self.identity.detect =
                Some(DetectView::failed("no ESP32 port found: plug in the board"));
            return;
        };
        if self
            .identity
            .port
            .as_ref()
            .is_none_or(|known| !known.eq_ignore_ascii_case(&port))
        {
            self.identity = Identity {
                port: Some(port.clone()),
                ..Identity::default()
            };
            self.firmware = None;
        }
        self.log(format!(
            "detect board: reading the chip on {port}; the ESP32 restarts and the Switch link drops for a few seconds"
        ));
        self.close_link();
        self.detecting = true;
        self.pairing.cancel();
        self.identity.detect = Some(DetectView::running());
        let tx = self.msg_tx.clone();
        let spawned = thread::Builder::new()
            .name("flash-worker".to_string())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| runner.detect(&port)));
                let result = match result {
                    Ok(r) => r,
                    Err(p) => Err(format!(
                        "the detection panicked: {}",
                        panic_text(p.as_ref())
                    )),
                };
                let _ = tx.send(Msg::DetectDone(port, result));
            });
        if let Err(e) = spawned {
            self.detecting = false;
            self.identity.detect = Some(DetectView::failed(format!(
                "cannot start the detection worker: {e}"
            )));
        }
    }

    fn detect_done(&mut self, port: String, result: Result<DeviceFacts, String>) {
        let now = self.clock.now();
        self.detecting = false;
        match result {
            Ok(facts) => {
                let d = Detected::new(&port, facts);
                self.log(format!("detect board: {} on {port}", d.facts.summary()));
                let view = DetectView::of(&d);
                match &view.message {
                    Some(why) => self.log(format!("detect board: {why}")),
                    None => {
                        let ids: Vec<&str> =
                            view.candidates.iter().map(|c| c.id.as_str()).collect();
                        self.log(format!("detect board: fits {}", ids.join(", ")));
                    }
                }
                self.identity.detect = Some(view);
                self.identity.detected = Some(d);
            }
            Err(e) => {
                self.log(format!("detect board failed: {e}"));
                self.identity.detect = Some(DetectView::failed(e));
            }
        }
        self.next_link_search = now + 1.0; // the board restarted
        self.rescan_until = now + RESCAN_WINDOW;
    }

    fn flash_done(&mut self, result: Result<(), String>) {
        let now = self.clock.now();
        self.flashing = false;
        match result {
            Ok(()) => {
                self.log("flash: done; reopening the port");
                // The new firmware tells its version: INFO when the link is back (COMMAND 0x03 goes out with the
                // first STATUS), the boot LOG for a legacy one. What the old one said no longer holds.
                self.firmware = None;
                self.identity.legacy = false;
            }
            Err(e) => {
                self.log(format!("flash failed: {e}"));
                self.emit(BridgeEvent::Flash(FlashProgress::error(e)));
            }
        }
        self.next_link_search = now + 1.0; // the board reboots
        self.rescan_until = now + RESCAN_WINDOW;
    }
}

/// The log line for an INFO frame: `firmware: C 0.3.0, board esp32-devkit, ESP32 v3.1, BD address ...`.
fn describe_info(i: &EspInfo) -> String {
    let implementation = match i.implementation {
        Some("c") => "C",
        Some("rust") => "Rust",
        _ => "unknown implementation,",
    };
    let mut line = format!("firmware: {implementation} {}", i.version);
    if let Some(tag) = &i.build_tag {
        line.push_str(&format!(" ({tag})"));
    }
    if i.debug_build {
        line.push_str(", debug build");
    }
    line.push_str(&format!(", board {}", i.board_id));
    if i.chip != "unknown" {
        line.push_str(&format!(", {}", i.chip.to_uppercase()));
        if let Some(rev) = &i.chip_revision {
            line.push_str(&format!(" {rev}"));
        }
    }
    match &i.bd_addr {
        Some(a) => line.push_str(&format!(", BD address {a}")),
        None => line.push_str(", BD address not known yet"),
    }
    line
}

fn format_leds(b: u8) -> String {
    let (solid, flash) = (b & 0x0F, b >> 4);
    (0..4)
        .map(|i| {
            if solid >> i & 1 == 1 {
                '#'
            } else if flash >> i & 1 == 1 {
                '*'
            } else {
                '-'
            }
        })
        .collect()
}

fn panic_text(p: &(dyn Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_string()
    }
}

// ------------------------------------------------------------------ Bridge

/// The handle the shell holds: commands in, state out. All methods return at once except
/// [`latency_summary`](Bridge::latency_summary), [`list_devices`](Bridge::list_devices) and
/// [`shutdown`](Bridge::shutdown).
pub struct Bridge {
    tx: Sender<Msg>,
    shared: Arc<BridgeShared>,
    join: Mutex<Option<JoinHandle<()>>>,
    hotplug: Mutex<Option<crate::hotplug::HotplugWatcher>>,
}

impl Bridge {
    /// Start the supervisor thread with the real devices and register for hot-plug events. Nothing
    /// runs until [`Command::Start`].
    pub fn spawn(
        settings: Settings,
        sink: Arc<dyn Fn(BridgeEvent) + Send + Sync>,
        flasher: Option<Arc<dyn FlashRunner>>,
    ) -> Bridge {
        let opts = BridgeOptions::default();
        let bridge = Bridge::spawn_with(settings, sink, flasher, opts, move || {
            BridgeDeps::system(opts.priority)
        });
        let tx = bridge.tx.clone();
        let watcher = crate::hotplug::HotplugWatcher::start(move || {
            let _ = tx.send(Msg::Cmd(Command::DevicesChanged));
        });
        match watcher {
            Ok(w) => *bridge.hotplug.lock().unwrap_or_else(|e| e.into_inner()) = Some(w),
            Err(e) => {
                tracing::warn!(target: "bridge", "hot-plug notifications unavailable ({e}); polling instead")
            }
        }
        bridge
    }

    /// [`spawn`](Self::spawn) with options and devices of the caller's choice (`headless`, tests). `deps`
    /// runs on the supervisor thread, so the devices it builds need not be `Send`.
    pub fn spawn_with(
        settings: Settings,
        sink: Arc<dyn Fn(BridgeEvent) + Send + Sync>,
        flasher: Option<Arc<dyn FlashRunner>>,
        opts: BridgeOptions,
        deps: impl FnOnce() -> BridgeDeps + Send + 'static,
    ) -> Bridge {
        let (tx, rx) = unbounded();
        let shared = Arc::new(BridgeShared {
            state: Mutex::new(BridgeState::stopped(&settings)),
            log: Mutex::new(VecDeque::new()),
        });
        let thread_tx = tx.clone();
        let thread_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("bridge-supervisor".to_string())
            .spawn(move || {
                let mut sup = Supervisor::build(
                    settings,
                    sink,
                    flasher,
                    opts,
                    deps(),
                    thread_tx,
                    thread_shared,
                );
                supervise(&mut sup, &rx);
            })
            .expect("spawn the supervisor thread");
        Bridge {
            tx,
            shared,
            join: Mutex::new(Some(handle)),
            hotplug: Mutex::new(None),
        }
    }

    /// Queue a command. Never blocks.
    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(Msg::Cmd(cmd));
    }

    /// The last published state (a clone).
    pub fn state(&self) -> BridgeState {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The last [`LOG_RING`] log lines, oldest first (the page's `get_log`: a window opened late still
    /// shows them).
    pub fn log_snapshot(&self) -> Vec<LogLine> {
        self.shared
            .log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// `format_summary` text since the start or the last reset. Waits for the supervisor (at most 2 s);
    /// empty when it is gone.
    pub fn latency_summary(&self) -> Vec<String> {
        let (tx, rx) = unbounded();
        if self.tx.send(Msg::Summary(tx)).is_err() {
            return Vec::new();
        }
        rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
    }

    /// The pads and ports found now (enumerates; at most 3 s).
    pub fn list_devices(&self) -> Candidates {
        let (tx, rx) = unbounded();
        if self.tx.send(Msg::ListDevices(tx)).is_err() {
            return Candidates::default();
        }
        rx.recv_timeout(Duration::from_secs(3)).unwrap_or_default()
    }

    /// Stop the threads, zero the rumble, close the ports, restore the timer and priority; returns when
    /// the supervisor thread has ended.
    pub fn shutdown(self) {
        self.stop_threads();
    }

    fn stop_threads(&self) {
        let _ = self.tx.send(Msg::Cmd(Command::Shutdown));
        *self.hotplug.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(h) = self.join.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = h.join();
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop_threads();
    }
}

/// The next live frame is due one period after this one was due, so a late tick is made up by the next one
/// (the rate stays 30 Hz); a supervisor that fell more than a period behind starts again from now instead of
/// sending a burst.
fn next_live_due(due: f64, now: f64) -> f64 {
    let next = due + LIVE_PERIOD;
    if next + LIVE_SLACK < now {
        now + LIVE_PERIOD
    } else {
        next
    }
}

/// When the next scheduled tick is due. The grid advances by exactly one period per tick, so the work of a
/// tick and the oversleep of the wait (the timer resolution) do not add up to a lower rate; one that fell a whole
/// period behind (a stall, a suspended machine) starts again from now instead of ticking in a burst.
///
/// Times are seconds of the bridge [`Clock`], so a test can drive it on a virtual one.
#[derive(Debug, Clone, Copy)]
pub struct TickGrid {
    period: f64,
    next: f64,
}

impl TickGrid {
    pub fn new(period: f64, now: f64) -> TickGrid {
        TickGrid {
            period,
            next: now + period,
        }
    }

    /// How long to wait for a message before the scheduled tick.
    pub fn wait(&self, now: f64) -> Duration {
        Duration::from_secs_f64((self.next - now).max(0.0))
    }

    /// The scheduled tick is due at `now`.
    pub fn due(&self, now: f64) -> bool {
        now >= self.next
    }

    /// The scheduled tick ran: move the grid on.
    pub fn advance(&mut self, now: f64) {
        self.next += self.period;
        if self.next <= now {
            self.next = now + self.period;
        }
    }
}

/// The supervisor thread's body: commands and a 30 Hz tick, under `catch_unwind` (a panic ends the
/// bridge with an error state, never the app). A command is followed by a tick at once (its effects show
/// without waiting); that extra tick does not move the scheduled ones.
fn supervise(sup: &mut Supervisor, rx: &Receiver<Msg>) {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let mut grid = TickGrid::new(TICK_SECS, sup.clock.now());
        loop {
            let mut scheduled = false;
            match rx.recv_timeout(grid.wait(sup.clock.now())) {
                Ok(msg) => {
                    if sup.handle_msg(msg) {
                        return;
                    }
                    while let Ok(m) = rx.try_recv() {
                        if sup.handle_msg(m) {
                            return;
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => scheduled = true,
                Err(RecvTimeoutError::Disconnected) => return,
            }
            sup.tick();
            // After the tick, so a long one counts as late; a command's extra tick leaves the grid alone until
            // its time comes (or passed meanwhile).
            let now = sup.clock.now();
            if scheduled || grid.due(now) {
                grid.advance(now);
            }
        }
    }));
    if let Err(p) = outcome {
        let msg = format!(
            "the bridge supervisor stopped unexpectedly: {}",
            panic_text(p.as_ref())
        );
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let now = sup.clock.now();
            sup.fail(msg);
            sup.publish_state();
            sup.flush_log(now, true);
        }));
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| sup.shutdown()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tick_grid_keeps_its_period_whatever_the_wake_up_lateness() {
        let mut grid = TickGrid::new(TICK_SECS, 0.0);
        let mut now = 0.0;
        for i in 1..=300 {
            now += grid.wait(now).as_secs_f64() + f64::from(i % 5) * 0.0004; // 0..1.6 ms late
            assert!(grid.due(now + 1e-9)); // the wait is rounded to whole nanoseconds
            grid.advance(now);
        }
        // 300 ticks end where the grid says, not 300 lateness values later
        assert!(
            (grid.next - 301.0 * TICK_SECS).abs() < 1e-9,
            "{}",
            grid.next
        );
    }

    #[test]
    fn a_tick_grid_that_fell_behind_starts_again_instead_of_bursting() {
        let mut grid = TickGrid::new(TICK_SECS, 0.0);
        grid.advance(5.0); // a stall of five seconds
        assert!((grid.next - (5.0 + TICK_SECS)).abs() < 1e-9);
        assert!(!grid.due(5.0));
    }

    #[test]
    fn the_next_live_frame_follows_the_schedule_not_the_tick() {
        let late = 0.004;
        let next = next_live_due(1.0, 1.0 + late);
        assert!(
            (next - (1.0 + LIVE_PERIOD)).abs() < 1e-12,
            "late by {late} s"
        );
        let far = next_live_due(1.0, 3.0);
        assert!(
            (far - (3.0 + LIVE_PERIOD)).abs() < 1e-12,
            "a stall starts again"
        );
    }
}
