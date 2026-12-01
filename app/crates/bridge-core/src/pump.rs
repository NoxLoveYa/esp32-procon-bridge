//! The `bridge-input` loop (design section 4.3): block in a HID
//! read for at most 8 ms; for every report parse, convert, encode and write one INPUT frame at once; when
//! the pad is quiet for 8 ms send the last state again; every 100 ms (while measuring) put a PING in
//! front of the INPUT in the same write; step the rumble.
//!
//! Hot-path rules (no allocation after setup, no lock shared with the supervisor, no logging, no sleeps)
//! hold for [`Pump::step`] in steady state. They are enforced by `tests/no_alloc.rs`. What allocates, on
//! purpose, is only the failure path (an error message string) and the hand-off of a new pad or link.
//!
//! The loop lives in a [`Pump`] so tests can drive it one [`Pump::step`] at a time on a virtual clock;
//! [`spawn_input`] runs it on the `bridge-input` thread with the scheduling of [`crate::sys`].
//!
//! With a pad and no link the loop still parses, converts and publishes the live state and writes nothing
//! (Python's `NullLink`); with a link and no pad it parks and only writes control frames.

use std::any::Any;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use procon_protocol::{encode_input, encode_ping_input, INPUT_LEN};

use crate::convert::{ConvSettings, Converter};
use crate::hid::READ_BUFFER_LEN;
use crate::io::{
    Clock, FrameWriter, Handoff, HidPort, InputCtl, LinkLost, LinkShared, LiveState, PadLost,
    PadSetup, PingTable, ReportSample,
};
use crate::parse::{
    build_rumble_report, parse_report_with, touch_layout_for, TouchLayout, DS_RUMBLE_LEN,
};
use crate::sys::{self, PriorityPref};
use crate::telemetry::{InputEnds, InputShared, PumpEvent};

/// HID read timeout: the last state is sent again when the pad is quiet this long.
pub const KEEPALIVE_MS: i32 = 8;
/// PING period while measuring.
pub const PING_INTERVAL: f64 = 0.1;
/// A non-zero rumble report is sent again this often.
pub const RUMBLE_REFRESH: f64 = 0.25;
/// Rumble stops when the ESP32 has been silent this long.
pub const ESP_SILENCE_LIMIT: f64 = 3.0;
/// At most one output report per this many seconds.
pub const RUMBLE_MIN_GAP: f64 = 0.01;
/// Reports in a row that fail to parse, with none ever parsed, before [`PumpEvent::NotParsing`].
pub const NOT_PARSING_AFTER: u32 = 20;
/// Seconds without any report from a new pad before [`PumpEvent::NoReports`] (and every this often).
pub const NO_REPORTS_AFTER: f64 = 5.0;
/// Most stale reports dropped after a pad's first one (hidapi on Windows queues 64).
pub const MAX_STALE_REPORTS: u32 = 256;

/// What [`Pump::step`] wants the caller to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// Call `step` again at once (a read just blocked for as long as it wanted to).
    Continue,
    /// No pad: park for [`sys::IDLE_PARK`] (an unpark from a ring push ends it early) and call again.
    Idle,
    /// Stop was requested; everything is released. Do not call again.
    Stop,
}

struct PadRun {
    port: Box<dyn HidPort>,
    setup: PadSetup,
    /// Where this device's reports carry the touch block (a per-device quirk).
    touch_layout: TouchLayout,
    conv: Converter,
    have_state: bool,
    /// Reports that failed to parse, in a row from the start of this pad.
    unparsed: u32,
    /// Arrival time of the previous report (`None` until the first one).
    prev: Option<f64>,
    /// When the pad was attached, then the last "no reports" notice.
    started: f64,
    /// The first read of this pad has happened (the stale backlog was looked at).
    first_read_done: bool,
    rumble_failed: bool,
    written: (u8, u8),
    last_rumble_write: f64,
}

struct LinkRun {
    writer: Box<dyn FrameWriter>,
    shared: Arc<LinkShared>,
    token: u32,
    next_ping: f64,
}

impl LinkRun {
    /// One write: the INPUT frame, with a PING in front when `ping` (PROTOCOL.md). The PING's send time
    /// is stamped just before the write.
    fn send_input(
        &mut self,
        clock: &dyn Clock,
        payload: &[u8; INPUT_LEN],
        ping: bool,
    ) -> Result<(), LinkLost> {
        if ping {
            let token = PingTable::next_token(self.token);
            self.token = token;
            self.shared.pings.insert(token, clock.now());
            self.writer.write(&encode_ping_input(token, payload))
        } else {
            self.writer.write(&encode_input(payload))
        }
    }
}

/// The input thread's state machine.
pub struct Pump {
    clock: Arc<dyn Clock>,
    ends: InputEnds,
    pad: Option<PadRun>,
    link: Option<LinkRun>,
    /// The latest settings from `InputCtl::Conv`; `None` until the supervisor sent any (a pad then starts
    /// with the settings it was set up with).
    settings: Option<ConvSettings>,
    ping_on: bool,
    /// Scratch for the live state; a copy is published per report.
    live: LiveState,
    buf: [u8; READ_BUFFER_LEN],
}

impl Pump {
    pub fn new(clock: Arc<dyn Clock>, ends: InputEnds) -> Pump {
        Pump {
            clock,
            ends,
            pad: None,
            link: None,
            settings: None,
            ping_on: false,
            live: LiveState::default(),
            buf: [0; READ_BUFFER_LEN],
        }
    }

    /// A pad is attached.
    pub fn has_pad(&self) -> bool {
        self.pad.is_some()
    }

    /// A link writer is attached.
    pub fn has_link(&self) -> bool {
        self.link.is_some()
    }

    /// One iteration of the loop (the sketch of design section 4.3): stop flag, hand-offs, control
    /// messages, link error, then one blocking read and everything that follows from it.
    pub fn step(&mut self) -> Flow {
        if self.ends.shared.stop_requested() {
            self.shutdown();
            return Flow::Stop;
        }
        self.drain_handoffs();
        if self.drain_ctl() {
            self.shutdown();
            return Flow::Stop;
        }
        if self.link.as_ref().is_some_and(|l| l.shared.has_error()) {
            self.drop_link("serial error reported by the receive thread".to_string());
        }
        if self.pad.is_none() {
            return Flow::Idle;
        }
        self.pump_pad();
        Flow::Continue
    }

    /// Run until stopped: park while there is no pad.
    pub fn run_loop(&mut self) {
        loop {
            match self.step() {
                Flow::Continue => {}
                Flow::Idle => thread::park_timeout(sys::IDLE_PARK),
                Flow::Stop => break,
            }
        }
    }

    /// Release the pad (stopping its motors) and the link. Idempotent.
    pub fn shutdown(&mut self) {
        self.drop_pad();
        self.drop_link_quiet();
    }

    // ------------------------------------------------------------ hand-off

    fn drain_handoffs(&mut self) {
        while let Ok(h) = self.ends.handoff.pop() {
            match h {
                Handoff::Pad(port, setup) => self.attach_pad(port, setup),
                Handoff::Link(writer, shared) => {
                    self.drop_link_quiet();
                    self.link = Some(LinkRun {
                        writer,
                        shared,
                        token: 0,
                        next_ping: 0.0,
                    });
                    self.ends.shared.set_link_present(true);
                }
                Handoff::DropPad => self.drop_pad(),
                Handoff::DropLink => self.drop_link_quiet(),
            }
        }
    }

    fn attach_pad(&mut self, port: Box<dyn HidPort>, setup: PadSetup) {
        self.drop_pad();
        let settings = self.settings.unwrap_or(setup.conv);
        self.pad = Some(PadRun {
            port,
            conv: Converter::from_settings(&setup.calibration, &settings),
            touch_layout: touch_layout_for(setup.vid, setup.pid, setup.format),
            setup,
            have_state: false,
            unparsed: 0,
            prev: None,
            started: self.clock.now(),
            first_read_done: false,
            rumble_failed: false,
            written: (0, 0),
            last_rumble_write: f64::NEG_INFINITY,
        });
        self.ends.shared.set_pad_present(true);
    }

    /// Apply the control ring; `true` when `Stop` was in it.
    fn drain_ctl(&mut self) -> bool {
        while let Ok(ctl) = self.ends.ctl.pop() {
            match ctl {
                InputCtl::Conv(s) => {
                    self.settings = Some(s);
                    if let Some(pad) = self.pad.as_mut() {
                        pad.conv.set_settings(&s);
                    }
                }
                InputCtl::Frame { len, bytes } => {
                    self.write_control(&bytes[..usize::from(len).min(16)])
                }
                InputCtl::Ping(on) => self.ping_on = on,
                InputCtl::Stop => return true,
            }
        }
        false
    }

    /// A COMMAND / CONFIG frame, written as it is. Dropped without a link.
    fn write_control(&mut self, frame: &[u8]) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        match link.writer.write(frame) {
            Ok(()) => self.ends.shared.count_ctl_frame(),
            Err(e) => self.drop_link(e.0),
        }
    }

    // --------------------------------------------------------------- loss

    fn emit(&mut self, event: PumpEvent) {
        if self.ends.events.push(event).is_err() {
            self.ends.shared.count_event_dropped();
        }
    }

    /// Drop the link and tell the supervisor why.
    fn drop_link(&mut self, why: String) {
        if self.link.take().is_some() {
            self.ends.shared.set_link_present(false);
            self.emit(PumpEvent::LinkLost(why));
        }
    }

    fn drop_link_quiet(&mut self) {
        if self.link.take().is_some() {
            self.ends.shared.set_link_present(false);
        }
    }

    /// Stop the motors (best effort) and release the pad; the live view goes back to neutral.
    fn drop_pad(&mut self) {
        if let Some(mut pad) = self.pad.take() {
            if pad.written != (0, 0) && write_rumble(&mut pad, 0, 0) {
                self.ends.shared.count_rumble_write();
            }
            drop(pad);
            self.ends.shared.set_pad_present(false);
            self.live = LiveState {
                reports: self.ends.shared.reports(),
                ..LiveState::default()
            };
            self.ends.live.write(self.live.clone());
        }
    }

    // ------------------------------------------------------------ the loop

    /// Read, convert, write, publish, rumble: the body of Python's `while not stop_requested`.
    fn pump_pad(&mut self) {
        let mut pad_lost: Option<PadLost> = None;
        let mut link_lost: Option<LinkLost> = None;
        {
            let Pump {
                clock,
                ends,
                pad,
                link,
                settings,
                ping_on,
                live,
                buf,
                ..
            } = self;
            let Some(p) = pad.as_mut() else {
                return;
            };
            match p.port.read(&mut buf[..], KEEPALIVE_MS) {
                Err(e) => pad_lost = Some(e),
                Ok(mut n) => {
                    let mut t0 = clock.now();
                    if !p.first_read_done {
                        p.first_read_done = true;
                        if n > 0 {
                            // Windows queued reports from the moment the pad was opened (about 60,
                            // measured), and the first reads would hand them out as a burst. Only the
                            // newest is worth sending.
                            let mut scratch = [0u8; READ_BUFFER_LEN];
                            let mut stale = 0u32;
                            while stale < MAX_STALE_REPORTS {
                                match p.port.read_queued(&mut scratch) {
                                    Ok(m) if m > 0 => {
                                        buf[..m].copy_from_slice(&scratch[..m]);
                                        n = m;
                                        t0 = clock.now();
                                        stale += 1;
                                    }
                                    // none left, or the pad failed (the next read reports that)
                                    _ => break,
                                }
                            }
                            ends.shared.count_stale(stale);
                        }
                    }
                    if n > 0 {
                        match parse_report_with(p.setup.format, p.touch_layout, &buf[..n]) {
                            None => {
                                p.unparsed = p.unparsed.saturating_add(1);
                                ends.shared.count_unparsed();
                                if p.unparsed == NOT_PARSING_AFTER && !p.have_state {
                                    let event = PumpEvent::NotParsing {
                                        format: p.setup.format,
                                        first_byte: buf[0],
                                        len: n,
                                    };
                                    if ends.events.push(event).is_err() {
                                        ends.shared.count_event_dropped();
                                    }
                                }
                            }
                            Some(st) => {
                                p.conv.update(&st, t0);
                                p.have_state = true;
                                let payload = p.conv.payload(t0);
                                if let Err(e) = deliver(link, &**clock, *ping_on, &payload, t0) {
                                    link_lost = Some(e);
                                } else {
                                    // PC time: read returned -> write returned (Python `proc`).
                                    let proc = clock.now() - t0;
                                    let interval =
                                        p.prev.map_or(ReportSample::NO_INTERVAL, |prev| t0 - prev);
                                    if ends.samples.push(ReportSample { interval, proc }).is_err() {
                                        ends.shared.count_sample_dropped();
                                    }
                                }
                                p.prev = Some(t0);
                                ends.shared.count_report();
                                live.pad = st;
                                live.head = p.conv.head();
                                live.imu_newest = p.conv.imu_newest();
                                live.stalled = p.conv.stalled(t0);
                                live.touch = p.conv.touch_live(t0);
                                live.set_raw(&buf[..n]);
                                live.reports = ends.shared.reports();
                                ends.live.write(live.clone());
                            }
                        }
                    } else if p.have_state {
                        // The pad is quiet: send the last state again (its IMU window moves on with time).
                        let payload = p.conv.payload(t0);
                        if let Err(e) = deliver(link, &**clock, *ping_on, &payload, t0) {
                            link_lost = Some(e);
                        }
                        ends.shared.count_keepalive();
                        live.imu_newest = p.conv.imu_newest();
                        live.stalled = p.conv.stalled(t0);
                        // the stale guard and the release decay show here too
                        live.touch = p.conv.touch_live(t0);
                        ends.live.write(live.clone());
                    } else if t0 - p.started > NO_REPORTS_AFTER && p.unparsed == 0 {
                        if ends.events.push(PumpEvent::NoReports).is_err() {
                            ends.shared.count_event_dropped();
                        }
                        p.started = t0;
                    }
                    let wanted = settings.map_or(p.setup.conv.rumble, |s| s.rumble);
                    rumble_step(p, link.as_ref(), wanted, t0, ends);
                }
            }
        }
        if let Some(e) = pad_lost {
            self.drop_pad();
            self.emit(PumpEvent::PadLost(e.0));
        }
        if let Some(e) = link_lost {
            self.drop_link(e.0);
        }
    }
}

/// Write one INPUT (with a PING when one is due) to the link, if there is one, and move the PING timer.
fn deliver(
    link: &mut Option<LinkRun>,
    clock: &dyn Clock,
    ping_on: bool,
    payload: &[u8; INPUT_LEN],
    t0: f64,
) -> Result<(), LinkLost> {
    let Some(link) = link.as_mut() else {
        return Ok(());
    };
    let due = ping_on && t0 >= link.next_ping;
    link.send_input(clock, payload, due)?;
    if due {
        link.next_ping = t0 + PING_INTERVAL;
    }
    Ok(())
}

/// One output report to the pad. A refusal switches rumble off for this pad (Python `_rumble_failed`).
fn write_rumble(pad: &mut PadRun, large: u8, small: u8) -> bool {
    if !pad.setup.rumble_capable() || pad.rumble_failed {
        return true;
    }
    let mut report = [0u8; DS_RUMBLE_LEN];
    let len = build_rumble_report(pad.setup.format, large, small, &mut report);
    if pad.port.write(&report[..len]).is_err() {
        pad.rumble_failed = true;
        return false;
    }
    true
}

/// The rumble step of the loop: follow the motors the ESP32 asked for, at most once per 10 ms, refreshed
/// every 250 ms while non-zero, zero after 3 s of ESP32 silence. Only for a pad with motors on USB, and
/// only while the user wants rumble.
fn rumble_step(
    pad: &mut PadRun,
    link: Option<&LinkRun>,
    wanted: bool,
    t0: f64,
    ends: &mut InputEnds,
) {
    if !pad.setup.rumble_capable() || pad.rumble_failed {
        return;
    }
    let target = match link {
        Some(l) if wanted && t0 - l.shared.last_rx() <= ESP_SILENCE_LIMIT => l.shared.motors(),
        _ => (0, 0),
    };
    let due =
        target != pad.written || (target != (0, 0) && t0 - pad.last_rumble_write > RUMBLE_REFRESH);
    if !due || t0 - pad.last_rumble_write < RUMBLE_MIN_GAP {
        return;
    }
    if write_rumble(pad, target.0, target.1) {
        pad.written = target;
        pad.last_rumble_write = t0;
        ends.shared.count_rumble_write();
    } else if ends
        .events
        .push(PumpEvent::RumbleFailed("output report refused".to_string()))
        .is_err()
    {
        ends.shared.count_event_dropped();
    }
}

// ------------------------------------------------------------------ thread

/// The running `bridge-input` thread.
pub struct InputThread {
    handle: JoinHandle<()>,
    shared: Arc<InputShared>,
}

impl InputThread {
    pub fn shared(&self) -> &Arc<InputShared> {
        &self.shared
    }

    /// Ask the thread to end and wait for it (a read in progress finishes first, at most 8 ms).
    pub fn stop_and_join(self) -> thread::Result<()> {
        self.shared.request_stop();
        self.handle.join()
    }

    /// Wait for the thread (after a stop was requested some other way).
    pub fn join(self) -> thread::Result<()> {
        self.handle.join()
    }
}

/// Start `bridge-input`: it tunes itself with `pref` (design section 4.6), publishes the applied mode in
/// [`InputShared::priority`], then runs the pump under `catch_unwind`: a panic ends the thread with a
/// [`PumpEvent::Exited`] carrying the message, never the app.
pub fn spawn_input(
    clock: Arc<dyn Clock>,
    ends: InputEnds,
    pref: PriorityPref,
) -> io::Result<InputThread> {
    let shared = Arc::clone(&ends.shared);
    let handle = thread::Builder::new()
        .name("bridge-input".to_string())
        .spawn(move || input_main(clock, ends, pref))?;
    Ok(InputThread { handle, shared })
}

fn input_main(clock: Arc<dyn Clock>, ends: InputEnds, pref: PriorityPref) {
    let shared = Arc::clone(&ends.shared);
    shared.register_thread(thread::current());
    let tuning = sys::tune_input_thread(pref);
    shared.set_priority(tuning.mode());
    shared.set_running(true);
    let mut pump = Pump::new(clock, ends);
    let outcome = catch_unwind(AssertUnwindSafe(|| pump.run_loop()));
    let panic = outcome.err().map(|p| panic_text(p.as_ref()));
    // Stop the motors and release the devices even after a panic; a second panic must not escape.
    let _ = catch_unwind(AssertUnwindSafe(|| pump.shutdown()));
    pump.emit(PumpEvent::Exited { panic });
    shared.set_running(false);
    drop(tuning);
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
