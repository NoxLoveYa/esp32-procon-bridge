//! What the bridge reports and what it is told: the types of the public API (design sections 6 and 9.3).
//! Everything that reaches the page serialises with the field names of `app/src/api.ts` (snake_case).
//!
//! - in: [`Command`] (`Bridge::send`, never blocks);
//! - out: [`BridgeState`] (on change), [`LiveFrame`] (30 Hz while the window is visible),
//!   [`LatencySecond`] (1 Hz while running), [`LogLine`] batches (at most 4 Hz), [`FlashProgress`],
//!   all as [`BridgeEvent`]s through the sink given to `Bridge::spawn`.
//! - the flash hand-off: [`FlashRunner`] and [`FlashJob`], implemented by the shell over `firmware-flash`.

use std::any::Any;
use std::sync::Arc;

use procon_boards::DeviceFacts;
use procon_protocol::{Stats, CONFIG_KEYS};
use serde::Serialize;

use crate::board::{self, BoardChoice, BoardInputs, DetectView, EspInfo};
use crate::discovery::{PadBus, PadInfo, PortInfo};
use crate::io::LiveState;
use crate::pairing::PairStep;
use crate::parse::Format;
use crate::settings::Settings;
use crate::stats::{estimate_ms, summarize, Window};
use crate::touch::TouchLive;

/// Where the bridge is, in one word (the page maps it to a headline, `ui/phase.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    /// The user stopped it (or it never started).
    Stopped,
    /// Running, looking for the ESP32 port.
    Searching,
    /// The port is open, no STATUS from the board yet.
    LinkOpen,
    /// The ESP32 answers. No pad yet.
    Ready,
    /// Pad and ESP32 both there: INPUT frames flow.
    Streaming,
    Flashing,
    /// The port is released while espflash reads the chip ("Detect board"); the ESP32 restarts at the end.
    Detecting,
    /// The bridge cannot go on until the user acts (the input thread died, ...); see `error`.
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CalibrationSource {
    Device,
    Nominal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ControllerState {
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub layout: Format,
    pub bus: PadBus,
    pub calibration: CalibrationSource,
    /// Rumble can reach this pad (it has motors, it is on USB) and the user wants it.
    pub rumble: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SwitchStatus {
    /// 0 idle, 1 pairing, 2 connecting, 3 handshake, 4 streaming.
    pub state: u8,
    /// Player LEDs: solid in the low nibble, flashing in the high nibble.
    pub leds: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EspState {
    pub port: String,
    pub chip: String,
    pub status: Option<SwitchStatus>,
    /// `x.y.z` from the firmware's INFO frame, else from the boot LOG (which a legacy firmware only sends
    /// when it restarts while the app has the port).
    pub firmware: Option<String>,
    /// A STATS frame of another length than 26 arrived: the firmware is older than this app.
    pub firmware_outdated: bool,
    /// What the firmware's INFO frame said on this link: implementation, board, chip, BD address. `None` until
    /// it answers (and for a legacy firmware).
    pub info: Option<EspInfo>,
    /// The protocol revision of the firmware: 2 or more when it answers INFO, 1 when it did not answer three
    /// requests in 1.5 s (a legacy firmware, 0.2.x), `None` while the app is still asking.
    pub protocol: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkProblemKind {
    PortBusy,
    NoFirmwareAnswer,
    WriteFails,
    Lost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkProblem {
    pub kind: LinkProblemKind,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PairingView {
    pub step: PairStep,
    pub message: Option<String>,
}

impl Default for PairingView {
    fn default() -> Self {
        PairingView {
            step: PairStep::Idle,
            message: None,
        }
    }
}

/// The firmware's answer to one CONFIG key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConfigReply {
    Applied,
    Rejected,
    NoReply,
}

/// One row of the settings panel: what the user set, what the ESP32 reports, how it answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigEntry {
    pub key: String,
    /// `None` = the user left it at the firmware default.
    pub desired: Option<u16>,
    /// From the latest fresh STATS frame.
    pub reported: Option<u16>,
    pub reply: Option<ConfigReply>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Candidates {
    pub pads: Vec<PadInfo>,
    pub ports: Vec<PortInfo>,
}

/// The whole picture, published on change.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BridgeState {
    pub running: bool,
    pub phase: Phase,
    /// `"mmcss-games-high" | "time-critical" | "normal"`, `None` while the input thread is not running.
    pub priority: Option<&'static str>,
    pub controller: Option<ControllerState>,
    pub controller_hint: Option<String>,
    pub esp: Option<EspState>,
    pub link_problem: Option<LinkProblem>,
    pub pairing: PairingView,
    pub config: Vec<ConfigEntry>,
    pub eff_gap_ms: Option<u16>,
    pub candidates: Candidates,
    pub error: Option<String>,
    /// The board the app works with and where that came from (override, firmware INFO, chip detection, a
    /// guess); `None` when nothing says, or when the chip that was read cannot run the bridge.
    pub board: Option<BoardChoice>,
    /// The last "Detect board".
    pub detect: DetectView,
}

impl BridgeState {
    /// The state before anything ran: stopped, nothing found.
    pub fn stopped(settings: &Settings) -> BridgeState {
        BridgeState {
            running: false,
            phase: Phase::Stopped,
            priority: None,
            controller: None,
            controller_hint: None,
            esp: None,
            link_problem: None,
            pairing: PairingView::default(),
            config: config_entries(settings, None, &[]),
            eff_gap_ms: None,
            candidates: Candidates::default(),
            error: None,
            board: board::choose(&BoardInputs {
                override_id: settings.devices.board.as_deref(),
                ..BoardInputs::default()
            }),
            detect: DetectView::idle(),
        }
    }
}

/// The `config` rows: one per key of the table, in table order. `replies` are `(key id, reply)`.
pub fn config_entries(
    settings: &Settings,
    stats: Option<&Stats>,
    replies: &[(u8, ConfigReply)],
) -> Vec<ConfigEntry> {
    CONFIG_KEYS
        .iter()
        .map(|k| ConfigEntry {
            key: k.name.to_string(),
            desired: settings.esp_value(k.name),
            reported: stats.and_then(|s| match k.name {
                "gap" => Some(s.gap_ms),
                "mode" => Some(s.mode),
                "gyro" => Some(s.gyro),
                "sniff" => Some(s.allow_sniff),
                _ => None,
            }),
            reply: replies
                .iter()
                .rev()
                .find(|(id, _)| *id == k.id)
                .map(|(_, r)| *r),
        })
        .collect()
}

// -------------------------------------------------------------------- live

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LivePs {
    pub lx: u8,
    pub ly: u8,
    pub rx: u8,
    pub ry: u8,
    pub l2: u8,
    pub r2: u8,
    /// 0 = north, clockwise, 8 = neutral.
    pub hat: u8,
    /// `PadState::buttons_mask` bits.
    pub buttons: u32,
    /// The two touch points as `[active, id, x, y]` (pad units: 1920 wide, 1080 high, 942 on a DualShock 4).
    pub touch: [(bool, u8, u16, u16); 2],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LiveSw {
    pub buttons: [u8; 3],
    /// 12-bit, centre 2048, up = larger.
    pub ls: [u16; 2],
    pub rs: [u16; 2],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LiveImu {
    pub accel: [i16; 3],
    pub gyro: [i16; 3],
}

/// The controller view, 30 Hz while the window is visible (`LiveFrame` of `api.ts`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveFrame {
    pub ps: LivePs,
    pub sw: LiveSw,
    pub imu: LiveImu,
    pub stalled: bool,
    pub pad_hz: f64,
    /// The touchpad joystick's operating point; `None` unless the mode is joystick (design section 6.3).
    pub touch: Option<TouchLive>,
    /// Hex of the last report, only while the Raw report view is open.
    pub raw: Option<String>,
}

fn unpack_stick(b: &[u8]) -> [u16; 2] {
    let x = u16::from(b[0]) | (u16::from(b[1] & 0x0F) << 8);
    let y = u16::from(b[1] >> 4) | (u16::from(b[2]) << 4);
    [x, y]
}

impl LiveFrame {
    pub fn from_live(live: &LiveState, pad_hz: f64, with_raw: bool) -> LiveFrame {
        let p = &live.pad;
        let h = &live.head;
        let s = &live.imu_newest;
        LiveFrame {
            ps: LivePs {
                lx: p.lx,
                ly: p.ly,
                rx: p.rx,
                ry: p.ry,
                l2: p.l2,
                r2: p.r2,
                hat: p.hat,
                buttons: p.buttons_mask(),
                touch: p.touch.map(|t| (t.active, t.id, t.x, t.y)),
            },
            sw: LiveSw {
                buttons: [h[0], h[1], h[2]],
                ls: unpack_stick(&h[3..6]),
                rs: unpack_stick(&h[6..9]),
            },
            imu: LiveImu {
                accel: [s[0], s[1], s[2]],
                gyro: [s[3], s[4], s[5]],
            },
            stalled: live.stalled,
            pad_hz,
            touch: live.touch,
            raw: with_raw.then(|| {
                live.raw_bytes()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<Vec<_>>()
                    .join("")
            }),
        }
    }
}

// ----------------------------------------------------------------- latency

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct MsMeanSdMax {
    pub mean: f64,
    pub sd: f64,
    pub max: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct MsMeanMax {
    pub mean: f64,
    pub max: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct MsMeanMinMax {
    pub mean: f64,
    pub min: f64,
    pub max: f64,
}

/// The ESP32's STATS of the last second (`EspStats` of `api.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct EspStats {
    pub accepted: u16,
    pub refused: u16,
    pub inputs: u16,
    pub wait_avg_us: u16,
    pub wait_max_us: u16,
    pub enq_avg_us: u16,
    pub enq_max_us: u16,
    pub sniff_slots: u16,
    pub gap_ms: u16,
    pub mode: u16,
    pub gyro: u16,
    pub allow_sniff: u16,
    pub eff_gap_ms: u16,
}

impl From<&Stats> for EspStats {
    fn from(s: &Stats) -> EspStats {
        EspStats {
            accepted: s.accepted,
            refused: s.refused,
            inputs: s.inputs,
            wait_avg_us: s.wait_avg_us,
            wait_max_us: s.wait_max_us,
            enq_avg_us: s.enq_avg_us,
            enq_max_us: s.enq_max_us,
            sniff_slots: s.sniff_slots,
            gap_ms: s.gap_ms,
            mode: s.mode,
            gyro: s.gyro,
            allow_sniff: s.allow_sniff,
            eff_gap_ms: s.eff_gap_ms,
        }
    }
}

/// One second of measurements (`LatencySecond` of `api.ts`); times in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LatencySecond {
    /// Seconds into the run (since the bridge started or the statistics were reset).
    pub t: f64,
    pub pad_rate: f64,
    pub interval_ms: Option<MsMeanSdMax>,
    pub pc_ms: Option<MsMeanMax>,
    pub rtt_ms: Option<MsMeanMinMax>,
    pub esp: Option<EspStats>,
    pub bad_writes: u64,
    pub keepalives: u64,
    pub est_ms: Option<f64>,
}

impl LatencySecond {
    /// Summarise `w`, the last `dt` seconds, `t` seconds into the run.
    pub fn from_window(
        t: f64,
        dt: f64,
        w: &Window,
        esp: Option<&Stats>,
        keepalives: u64,
    ) -> LatencySecond {
        let iv = summarize(&w.intervals, false);
        let pr = summarize(&w.proc, false);
        let rt = summarize(&w.rtts, false);
        LatencySecond {
            t,
            pad_rate: w.proc.len() as f64 / dt.max(1e-9),
            interval_ms: iv.map(|s| MsMeanSdMax {
                mean: s.mean * 1000.0,
                sd: s.sd * 1000.0,
                max: s.max * 1000.0,
            }),
            pc_ms: pr.map(|s| MsMeanMax {
                mean: s.mean * 1000.0,
                max: s.max * 1000.0,
            }),
            rtt_ms: rt.map(|s| MsMeanMinMax {
                mean: s.mean * 1000.0,
                min: s.min * 1000.0,
                max: s.max * 1000.0,
            }),
            esp: esp.map(EspStats::from),
            bad_writes: w.bad_writes,
            keepalives,
            est_ms: estimate_ms(pr.map(|s| s.mean), rt.map(|s| s.mean), esp),
        }
    }
}

// --------------------------------------------------------------------- log

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LogSource {
    Esp32,
    App,
}

/// One line of the Log panel. `t` is Unix time in milliseconds (`new Date(t)` on the page).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LogLine {
    pub t: f64,
    pub source: LogSource,
    pub text: String,
}

// ------------------------------------------------------------------- flash

/// The stage of a flash job (`FlashProgress.stage` of `api.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FlashStage {
    Connecting,
    Erasing,
    Writing,
    Verifying,
    Resetting,
    Done,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FlashProgress {
    pub stage: FlashStage,
    pub segment: Option<String>,
    pub done: u64,
    pub total: u64,
    pub message: Option<String>,
}

impl FlashProgress {
    pub fn stage(stage: FlashStage) -> FlashProgress {
        FlashProgress {
            stage,
            segment: None,
            done: 0,
            total: 0,
            message: None,
        }
    }

    pub fn error(message: impl Into<String>) -> FlashProgress {
        FlashProgress {
            message: Some(message.into()),
            ..FlashProgress::stage(FlashStage::Error)
        }
    }
}

/// What to flash. Opaque to this crate: the shell builds it from `firmware-flash` types and its
/// [`FlashRunner`] knows how to read `payload` back (`downcast_ref`).
#[derive(Clone)]
pub struct FlashJob {
    pub payload: Arc<dyn Any + Send + Sync>,
    /// For the log ("bundled 0.2.0", a path).
    pub description: String,
}

impl FlashJob {
    pub fn new<T: Any + Send + Sync>(payload: T, description: impl Into<String>) -> FlashJob {
        FlashJob {
            payload: Arc::new(payload),
            description: description.into(),
        }
    }
}

impl std::fmt::Debug for FlashJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlashJob")
            .field("description", &self.description)
            .finish_non_exhaustive()
    }
}

/// Runs a flash job on the `flash-worker` thread while the bridge has released the port.
pub trait FlashRunner: Send + Sync {
    /// Flash `job` through `port` (`COM5`), reporting progress. The error text is shown to the user
    /// (the BOOT/EN hint included, when the runner knows it applies).
    fn flash(
        &self,
        port: &str,
        job: &FlashJob,
        progress: &mut dyn FnMut(FlashProgress),
    ) -> Result<(), String>;

    /// Read the chip behind `port` with espflash (chip, revision, flash size, features, MAC): "Detect
    /// board". Runs on the `flash-worker` thread with the port released; the board is reset once at the
    /// end. The error text is shown to the user.
    fn detect(&self, port: &str) -> Result<DeviceFacts, String> {
        let _ = port;
        Err("this build cannot read the chip of the board".to_string())
    }
}

// ------------------------------------------------------------------ in/out

/// What the shell asks for (`Bridge::send`).
#[derive(Debug)]
pub enum Command {
    /// The user wants the bridge to run: find the devices and stream.
    Start,
    /// Release the pad and the COM port.
    Stop,
    /// Forget the Switch and become discoverable (the page confirms first). Starts the link if needed.
    Pair,
    /// The page's "Cancel" while discoverable: stop showing the pairing attempt. (The firmware has no
    /// cancel command; it leaves pairing mode on its own.)
    CancelPair,
    /// COMMAND 0x02.
    RequestStatus,
    /// New settings, already validated by the shell: applied live (mapping, CONFIG keys that changed).
    ApplySettings(Box<Settings>),
    /// CONFIG 0xFF and forget every ESP32 key the user set.
    ResetEspConfig,
    /// `None` = automatic.
    SelectPort(Option<String>),
    SelectPad(Option<String>),
    /// The board override (`devices.board`); `None` = automatic. The shell has checked that the id is offered.
    SelectBoard(Option<String>),
    /// "Detect board": release the port, read the chip with espflash, reset the board once, reopen the port.
    DetectBoard,
    /// A device arrived or left (hot-plug callback): look again now.
    DevicesChanged,
    /// The window is shown: `live` events and PING run; hidden: they stop (unless "measure in
    /// background" is on).
    UiVisible(bool),
    /// The Raw report expander is open: `live.raw` carries the last report.
    SetRawReport(bool),
    ResetLatency,
    Flash(FlashJob),
    /// Stop everything and end the supervisor thread.
    Shutdown,
}

/// What the bridge tells the shell (the sink given to `Bridge::spawn`).
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum BridgeEvent {
    /// `bridge-state`: on change only.
    State(BridgeState),
    /// `live`: 30 Hz while the window is visible and a pad is open.
    Live(LiveFrame),
    /// `latency`: 1 Hz while running.
    Latency(LatencySecond),
    /// `bridge-log`: batches, at most 4 Hz.
    Log(Vec<LogLine>),
    /// `flash-progress`.
    Flash(FlashProgress),
    /// The supervisor changed the settings itself (a port or pad was chosen, the ESP32 keys were reset,
    /// the board answered on a new port): the shell stores them.
    Settings(Box<Settings>),
    /// One Python-identical `--latency` line per second (only with `BridgeOptions::latency_text`).
    LatencyLine(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::LiveState;
    use procon_protocol::pack_stick;

    #[test]
    fn the_live_frame_unpacks_the_switch_head_it_was_built_from() {
        let mut live = LiveState::default();
        let ls = pack_stick(2048, 4095);
        let rs = pack_stick(256, 3840);
        live.head = [0x04, 0x08, 0x40, ls[0], ls[1], ls[2], rs[0], rs[1], rs[2]];
        live.imu_newest = [-688, 0, 4038, 1, 2, 3];
        live.pad.l2 = 200;
        live.pad.cross = true;
        live.set_raw(&[0x01, 0xAB, 0x0F]);
        let f = LiveFrame::from_live(&live, 249.5, true);
        assert_eq!(f.sw.ls, [2048, 4095]);
        assert_eq!(f.sw.rs, [256, 3840]);
        assert_eq!(f.sw.buttons, [0x04, 0x08, 0x40]);
        assert_eq!(f.imu.accel, [-688, 0, 4038]);
        assert_eq!(f.imu.gyro, [1, 2, 3]);
        assert_eq!(f.ps.l2, 200);
        assert_eq!(f.ps.buttons & 0b10, 0b10, "cross is bit 1");
        assert_eq!(f.raw.as_deref(), Some("01ab0f"));
        assert_eq!(LiveFrame::from_live(&live, 0.0, false).raw, None);
    }

    #[test]
    fn the_live_frame_carries_the_touch_points_and_the_joystick_operating_point() {
        use crate::parse::TouchPoint;
        let mut live = LiveState::default();
        live.pad.touch = [
            TouchPoint {
                active: true,
                id: 5,
                x: 1919,
                y: 1079,
            },
            TouchPoint::default(),
        ];
        // default mode: no operating point, the key is null for the page
        let v = serde_json::to_value(LiveFrame::from_live(&live, 250.0, false)).unwrap();
        assert_eq!(
            v["ps"]["touch"][0],
            serde_json::json!([true, 5, 1919, 1079])
        );
        assert_eq!(v["ps"]["touch"][1], serde_json::json!([false, 0, 0, 0]));
        assert!(v["touch"].is_null());
        // joystick mode
        live.touch = Some(TouchLive {
            out: [0.5, -0.25],
            m: 0.5,
            c: 0.25,
            speed: 0.75,
        });
        let f = LiveFrame::from_live(&live, 250.0, false);
        assert_eq!(f.touch, live.touch);
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(v["touch"]["out"], serde_json::json!([0.5, -0.25]));
        assert_eq!(
            (
                v["touch"]["m"].as_f64(),
                v["touch"]["c"].as_f64(),
                v["touch"]["speed"].as_f64()
            ),
            (Some(0.5), Some(0.25), Some(0.75))
        );
    }

    #[test]
    fn the_state_serialises_with_the_field_names_and_values_of_the_page() {
        let s = BridgeState::stopped(&Settings::default());
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["phase"], "stopped");
        assert_eq!(v["running"], false);
        assert_eq!(v["pairing"]["step"], "idle");
        assert!(v["controller"].is_null() && v["esp"].is_null() && v["priority"].is_null());
        assert_eq!(v["config"][0]["key"], "gap");
        assert!(v["config"][0]["desired"].is_null());
        assert_eq!(v["candidates"]["pads"], serde_json::json!([]));
        // nothing is known of the board before anything ran; the detection is idle
        assert!(v["board"].is_null());
        assert_eq!(v["detect"]["status"], "idle");
        assert_eq!(v["detect"]["candidates"], serde_json::json!([]));
        // the user's override is known at once
        let mut chosen = Settings::default();
        chosen.devices.board = Some("esp32-devkit".into());
        let v = serde_json::to_value(BridgeState::stopped(&chosen)).unwrap();
        assert_eq!(
            v["board"],
            serde_json::json!({
                "id": "esp32-devkit",
                "name": "ESP32 DevKit (ESP32-WROOM-32)",
                "source": "override",
                "known": true
            })
        );
        assert_eq!(serde_json::to_value(Phase::Detecting).unwrap(), "detecting");
        let e = EspState {
            port: "COM5".into(),
            chip: "esp32".into(),
            status: Some(SwitchStatus { state: 4, leds: 1 }),
            firmware: None,
            firmware_outdated: false,
            info: None,
            protocol: None,
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["status"]["state"], 4);
        assert!(v["info"].is_null() && v["protocol"].is_null());
        let p = LinkProblem {
            kind: LinkProblemKind::NoFirmwareAnswer,
            message: String::new(),
        };
        assert_eq!(
            serde_json::to_value(&p).unwrap()["kind"],
            "no-firmware-answer"
        );
        assert_eq!(
            serde_json::to_value(LinkProblemKind::PortBusy).unwrap(),
            "port-busy"
        );
        assert_eq!(serde_json::to_value(Phase::LinkOpen).unwrap(), "link-open");
        assert_eq!(
            serde_json::to_value(ConfigReply::NoReply).unwrap(),
            "no-reply"
        );
        assert_eq!(serde_json::to_value(LogSource::Esp32).unwrap(), "esp32");
        assert_eq!(
            serde_json::to_value(FlashStage::Verifying).unwrap(),
            "verifying"
        );
    }

    #[test]
    fn config_rows_follow_the_table_and_carry_what_was_set_reported_and_answered() {
        let mut settings = Settings::default();
        settings.set_esp("gap", 8).unwrap();
        let stats = Stats {
            accepted: 0,
            refused: 0,
            inputs: 0,
            wait_avg_us: 0,
            wait_max_us: 0,
            enq_avg_us: 0,
            enq_max_us: 0,
            sniff_slots: 0,
            gap_ms: 8,
            mode: 1,
            gyro: 2,
            allow_sniff: 0,
            eff_gap_ms: 8,
        };
        let rows = config_entries(&settings, Some(&stats), &[(0x01, ConfigReply::Applied)]);
        assert_eq!(rows.len(), CONFIG_KEYS.len());
        assert_eq!(
            rows[0],
            ConfigEntry {
                key: "gap".into(),
                desired: Some(8),
                reported: Some(8),
                reply: Some(ConfigReply::Applied)
            }
        );
        assert_eq!(rows[1].desired, None);
        assert_eq!(rows[1].reported, Some(1));
        assert_eq!(rows[1].reply, None);
    }

    #[test]
    fn a_latency_second_converts_to_milliseconds_and_estimates() {
        let w = Window {
            intervals: vec![0.004; 250],
            proc: vec![0.0001; 250],
            rtts: vec![0.0012, 0.0014],
            bad_writes: 2,
        };
        let l = LatencySecond::from_window(7.0, 1.0, &w, None, 3);
        assert_eq!(l.pad_rate, 250.0);
        assert!((l.interval_ms.unwrap().mean - 4.0).abs() < 1e-9);
        assert!((l.pc_ms.unwrap().mean - 0.1).abs() < 1e-9);
        let r = l.rtt_ms.unwrap();
        assert!((r.mean - 1.3).abs() < 1e-9 && (r.min - 1.2).abs() < 1e-9);
        assert_eq!((l.bad_writes, l.keepalives, l.est_ms), (2, 3, None));
        let empty = LatencySecond::from_window(1.0, 1.0, &Window::default(), None, 0);
        assert!(empty.interval_ms.is_none() && empty.pc_ms.is_none() && empty.rtt_ms.is_none());
    }
}
