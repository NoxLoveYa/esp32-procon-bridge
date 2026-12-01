//! Hand-off contracts shared by the pump, the link and the supervisor (design section 6).
//!
//! WP2 creates this file; WP3 implements `HidPort` and the input side, WP4 implements `FrameWriter`,
//! `ByteReader` and the RX/supervisor side. Everything here is allocation free on the hot path: fixed
//! arrays, atomics, `Copy` values. Types that carry heap data (`Box<dyn ..>`) only cross the supervisor
//! -> input hand-off ring (`Handoff`), built off the hot thread.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use procon_protocol::{Info, Stats, INFO_MAX_BOARD_ID_LEN, INFO_MAX_BUILD_TAG_LEN};
use thiserror::Error;

pub use crate::convert::ConvSettings;
use crate::parse::{Format, ImuCalibration, PadState};
use crate::touch::TouchLive;

/// Capacity of the supervisor -> `bridge-input` control ring ([`InputCtl`]).
pub const CTL_RING_CAPACITY: usize = 64;
/// Capacity of the supervisor -> `bridge-input` hand-off ring ([`Handoff`]).
pub const HANDOFF_RING_CAPACITY: usize = 4;
/// Capacity of the `bridge-input` -> supervisor sample ring ([`ReportSample`]).
pub const SAMPLE_RING_CAPACITY: usize = 4096;
/// Capacity of the `bridge-rx` -> supervisor event ring ([`RxEvent`]).
pub const RX_RING_CAPACITY: usize = 256;

/// Seconds since the bridge epoch. One implementation reads the OS clock ([`MonotonicClock`]), tests use
/// `testkit::VirtualClock`.
pub trait Clock: Send + Sync {
    fn now(&self) -> f64;
}

/// Seconds since the clock was created, from one `Instant` epoch (QPC on Windows).
#[derive(Debug, Clone, Copy)]
pub struct MonotonicClock {
    epoch: Instant,
}

impl MonotonicClock {
    pub fn new() -> Self {
        MonotonicClock {
            epoch: Instant::now(),
        }
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        MonotonicClock::new()
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }
}

/// The controller is gone (unplugged, read failed). Python `PadLost`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("controller lost: {0}")]
pub struct PadLost(pub String);

/// The serial link is gone (write failed, port removed). Python `LinkLost`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("serial link lost: {0}")]
pub struct LinkLost(pub String);

/// One opened HID pad. `bridge-input` owns it while streaming.
pub trait HidPort: Send {
    /// Block until a report arrives or `timeout_ms` (always > 0, never 0) passes; 0 = timeout.
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, PadLost>;
    /// Output report (rumble). Returns the bytes written.
    fn write(&mut self, report: &[u8]) -> Result<usize, PadLost>;
    /// Feature report; `buf[0]` = report id. Returns the bytes read (id included).
    fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, PadLost>;
    /// Take a report the OS has already queued, without waiting (hidapi `read_timeout(buf, 0)`, which
    /// polls and does not change the device's blocking mode); `Ok(0)` when none is queued. The pump
    /// calls it once per pad, right after the first report, to drop the backlog Windows builds up
    /// before the first read (about 60 reports, which would otherwise go out as one burst). The default
    /// says "nothing queued".
    fn read_queued(&mut self, _buf: &mut [u8]) -> Result<usize, PadLost> {
        Ok(0)
    }
}

/// The write half of the ESP32 link, owned by `bridge-input` (design section 4.5). One call = one write
/// of one frame, or of a PING in front of an INPUT. Never blocks.
pub trait FrameWriter: Send {
    fn write(&mut self, bytes: &[u8]) -> Result<(), LinkLost>;
}

/// The read half of the ESP32 link, owned by `bridge-rx`. `Ok(0)` = timeout (about 50 ms), so the
/// decoder's stale-frame rule runs.
pub trait ByteReader: Send {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, LinkLost>;
}

/// Slots of the [`PingTable`].
pub const PING_SLOTS: usize = 64;

/// Unanswered PINGs: 64 slots of `(token, send time)` indexed by `token % 64`. A newer PING overwrites
/// its slot (the eviction Python did with a dict and a lock). One writer (`bridge-input`) and one reader
/// (`bridge-rx`), wait-free. Token 0 means "empty", so tokens start at 1 and skip 0 when they wrap.
#[derive(Debug)]
pub struct PingTable {
    tokens: [AtomicU32; PING_SLOTS],
    sent_bits: [AtomicU64; PING_SLOTS],
}

impl Default for PingTable {
    fn default() -> Self {
        PingTable::new()
    }
}

impl PingTable {
    pub fn new() -> Self {
        PingTable {
            tokens: std::array::from_fn(|_| AtomicU32::new(0)),
            sent_bits: std::array::from_fn(|_| AtomicU64::new(0)),
        }
    }

    /// The token after `token` (`& 0xFFFFFFFF`, never 0).
    pub fn next_token(token: u32) -> u32 {
        match token.wrapping_add(1) {
            0 => 1,
            t => t,
        }
    }

    /// Record a PING sent at `sent` (seconds). Overwrites the slot of an older unanswered token.
    pub fn insert(&self, token: u32, sent: f64) {
        let i = token as usize % PING_SLOTS;
        self.tokens[i].store(0, Ordering::Release);
        self.sent_bits[i].store(sent.to_bits(), Ordering::Relaxed);
        self.tokens[i].store(token, Ordering::Release);
    }

    /// The send time of `token`, removing it; `None` when it was never sent, already answered or
    /// evicted.
    pub fn take(&self, token: u32) -> Option<f64> {
        if token == 0 {
            return None;
        }
        let i = token as usize % PING_SLOTS;
        if self.tokens[i].load(Ordering::Acquire) != token {
            return None;
        }
        let bits = self.sent_bits[i].load(Ordering::Relaxed);
        // The CAS fails when the writer reused the slot meanwhile: then `bits` may be the new PING's.
        self.tokens[i]
            .compare_exchange(token, 0, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| f64::from_bits(bits))
    }

    /// Slots currently holding an unanswered token (tests and diagnostics).
    pub fn pending(&self) -> usize {
        self.tokens
            .iter()
            .filter(|t| t.load(Ordering::Acquire) != 0)
            .count()
    }
}

/// The STATUS frame state last seen by `bridge-rx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub state: u8,
    pub leds: u8,
    /// STATUS frames received so far (wraps at 65535, never 0 after the first).
    pub count: u16,
}

/// Written by `bridge-rx`, read by `bridge-input` and the supervisor.
#[derive(Debug)]
pub struct LinkShared {
    /// `state | leds << 8 | (count & 0xffff) << 16`; count 0 = no STATUS yet.
    pub status: AtomicU32,
    /// `large | small << 8`.
    pub motors: AtomicU32,
    /// `f64` bits of the clock time of the last frame received.
    pub last_rx_bits: AtomicU64,
    /// The link failed (read/write error); `bridge-input` returns `LinkLost` on its next iteration.
    pub error: AtomicBool,
    /// `cfg ...` LOG lines received so far.
    pub cfg_replies: AtomicU32,
    pub pings: PingTable,
}

impl LinkShared {
    /// `now` = the clock time of the link opening (the ESP32-silence rule counts from it).
    pub fn new(now: f64) -> Self {
        LinkShared {
            status: AtomicU32::new(0),
            motors: AtomicU32::new(0),
            last_rx_bits: AtomicU64::new(now.to_bits()),
            error: AtomicBool::new(false),
            cfg_replies: AtomicU32::new(0),
            pings: PingTable::new(),
        }
    }

    /// Record a STATUS frame (single writer: `bridge-rx`).
    pub fn push_status(&self, state: u8, leds: u8) {
        let count = (self.status.load(Ordering::Relaxed) >> 16) as u16;
        let count = if count == u16::MAX { 1 } else { count + 1 };
        self.status.store(
            u32::from(state) | u32::from(leds) << 8 | u32::from(count) << 16,
            Ordering::Release,
        );
    }

    /// The latest STATUS, `None` before the first one.
    pub fn status(&self) -> Option<StatusSnapshot> {
        let v = self.status.load(Ordering::Acquire);
        let count = (v >> 16) as u16;
        (count != 0).then_some(StatusSnapshot {
            state: v as u8,
            leds: (v >> 8) as u8,
            count,
        })
    }

    /// STATUS frames received so far.
    pub fn status_count(&self) -> u16 {
        (self.status.load(Ordering::Acquire) >> 16) as u16
    }

    pub fn set_motors(&self, large: u8, small: u8) {
        self.motors
            .store(u32::from(large) | u32::from(small) << 8, Ordering::Release);
    }

    /// `(large, small)` motor targets.
    pub fn motors(&self) -> (u8, u8) {
        let v = self.motors.load(Ordering::Acquire);
        (v as u8, (v >> 8) as u8)
    }

    pub fn set_last_rx(&self, t: f64) {
        self.last_rx_bits.store(t.to_bits(), Ordering::Release);
    }

    pub fn last_rx(&self) -> f64 {
        f64::from_bits(self.last_rx_bits.load(Ordering::Acquire))
    }

    pub fn set_error(&self) {
        self.error.store(true, Ordering::Release);
    }

    pub fn has_error(&self) -> bool {
        self.error.load(Ordering::Acquire)
    }
}

/// What the supervisor learned while opening and setting up a pad (calibration, layout, bus). `Copy`:
/// no strings, so the input thread never allocates or frees. The pad's display name stays with the
/// supervisor.
#[derive(Debug, Clone, Copy)]
pub struct PadSetup {
    pub format: Format,
    pub bluetooth: bool,
    pub vid: u16,
    pub pid: u16,
    pub calibration: ImuCalibration,
    /// The device has motors (not in `parse::NO_RUMBLE`).
    pub has_motors: bool,
    /// Conversion settings to start with.
    pub conv: ConvSettings,
}

impl PadSetup {
    /// Python `PadSource.rumble_enabled` without the user's wish: motors and a USB bus. The pump also
    /// needs `conv.rumble`.
    pub fn rumble_capable(&self) -> bool {
        self.has_motors && !self.bluetooth
    }
}

/// Supervisor -> `bridge-input` (rtrb, capacity [`CTL_RING_CAPACITY`]).
#[derive(Debug, Clone, Copy)]
pub enum InputCtl {
    /// Layout, deadzone, trigger threshold, rumble on/off.
    Conv(ConvSettings),
    /// COMMAND / CONFIG frame bytes, written as they are.
    Frame {
        len: u8,
        bytes: [u8; 16],
    },
    /// PING on or off (only while the window is visible or "measure in background" is on).
    Ping(bool),
    Stop,
}

impl InputCtl {
    /// A control frame carrying `frame` (at most 16 bytes: COMMAND is 6, CONFIG is 8).
    pub fn frame(frame: &[u8]) -> Option<InputCtl> {
        if frame.len() > 16 {
            return None;
        }
        let mut bytes = [0u8; 16];
        bytes[..frame.len()].copy_from_slice(frame);
        Some(InputCtl::Frame {
            len: frame.len() as u8,
            bytes,
        })
    }
}

/// Supervisor -> `bridge-input` (rtrb, capacity [`HANDOFF_RING_CAPACITY`]); the boxes are built by the
/// supervisor. (WP3 added the `Arc<LinkShared>` to `Link`: the design's contract left no way for the
/// pump to reach the RX side's atomics.)
///
/// `PadSetup` is `Copy` and carries the conversion settings with the touchpad's (a few hundred bytes), so
/// the `Pad` variant is the large one; boxing it would make the input thread free memory.
#[allow(clippy::large_enum_variant)]
pub enum Handoff {
    /// Opened and set up (calibration, layout, bus) off the hot thread.
    Pad(Box<dyn HidPort>, PadSetup),
    /// The write half of a freshly opened link and the [`LinkShared`] its `bridge-rx` thread fills: the
    /// pump reads `error`, `motors` and `last_rx` from it and records PINGs in its `pings` table.
    Link(Box<dyn FrameWriter>, std::sync::Arc<LinkShared>),
    DropPad,
    DropLink,
}

/// `bridge-input` -> supervisor (rtrb, capacity [`SAMPLE_RING_CAPACITY`]), one per HID report.
#[derive(Debug, Clone, Copy)]
pub struct ReportSample {
    /// Seconds since the previous report's arrival; NaN for the first report of a pad (Python records
    /// `None`), see [`ReportSample::interval_opt`].
    pub interval: f64,
    /// Seconds from the read returning to the write returning (Python `proc`).
    pub proc: f64,
}

impl ReportSample {
    /// `interval` of the first report after a pad was opened.
    pub const NO_INTERVAL: f64 = f64::NAN;

    pub fn interval_opt(&self) -> Option<f64> {
        (!self.interval.is_nan()).then_some(self.interval)
    }
}

/// `bridge-rx` -> supervisor (rtrb, capacity [`RX_RING_CAPACITY`]).
///
/// LOG text is a fixed `[u8; 255]` so the RX thread never allocates; every ring slot is as large as the
/// LOG variant (about 264 bytes, 66 KB for the whole ring), which is why the size lint is allowed.
#[derive(Debug, Clone, Copy)]
#[allow(clippy::large_enum_variant)]
pub enum RxEvent {
    /// A PONG matched a PING: round trip, seconds.
    Rtt(f64),
    Status {
        state: u8,
        leds: u8,
    },
    Stats(Stats),
    /// One LOG line, ASCII bytes (`text[..len]`).
    Log {
        len: u8,
        text: [u8; 255],
    },
    Rumble([u8; 8]),
    /// A STATS frame of another length than 26 (older firmware); the payload length.
    BadStatsLen(u8),
    /// The boot LOG `procon-bridge x.y.z boot`: `version[..version_len]` = `x.y.z`.
    Boot {
        version_len: u8,
        version: [u8; 16],
    },
    /// An INFO frame (protocol revision 2): the firmware's board, version and implementation.
    Info(InfoEvent),
    /// An INFO frame that did not parse; the payload length.
    BadInfo(u8),
}

/// An INFO payload decoded into fixed arrays, so the RX thread allocates nothing for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InfoEvent {
    pub layout: u8,
    /// `IMPL_C` or `IMPL_RUST`; another value is a firmware this app does not know.
    pub implementation: u8,
    pub version: [u8; 3],
    pub build_flags: u8,
    pub capabilities: u16,
    pub protocol: u8,
    pub chip: u8,
    pub chip_revision: u16,
    pub bd_addr: [u8; 6],
    board_len: u8,
    board_id: [u8; INFO_MAX_BOARD_ID_LEN],
    tag_len: u8,
    build_tag: [u8; INFO_MAX_BUILD_TAG_LEN],
}

impl InfoEvent {
    /// Copy a parsed INFO. `parse_info` has already limited both strings to 32 ASCII bytes.
    pub fn from_info(info: &Info<'_>) -> InfoEvent {
        let mut board_id = [0u8; INFO_MAX_BOARD_ID_LEN];
        let n = info.board_id.len().min(INFO_MAX_BOARD_ID_LEN);
        board_id[..n].copy_from_slice(&info.board_id.as_bytes()[..n]);
        let mut build_tag = [0u8; INFO_MAX_BUILD_TAG_LEN];
        let m = info.build_tag.len().min(INFO_MAX_BUILD_TAG_LEN);
        build_tag[..m].copy_from_slice(&info.build_tag.as_bytes()[..m]);
        InfoEvent {
            layout: info.layout,
            implementation: info.implementation,
            version: info.version,
            build_flags: info.build_flags,
            capabilities: info.capabilities,
            protocol: info.protocol,
            chip: info.chip,
            chip_revision: info.chip_revision,
            bd_addr: info.bd_addr,
            board_len: n as u8,
            board_id,
            tag_len: m as u8,
            build_tag,
        }
    }

    /// The board id (`esp32-devkit`).
    pub fn board_id(&self) -> &str {
        std::str::from_utf8(&self.board_id[..usize::from(self.board_len)]).unwrap_or("")
    }

    /// The build tag (a git short sha, maybe with `-dirty`); empty when the firmware has none.
    pub fn build_tag(&self) -> &str {
        std::str::from_utf8(&self.build_tag[..usize::from(self.tag_len)]).unwrap_or("")
    }
}

impl RxEvent {
    /// A LOG event from `text` (cut at 255 bytes).
    pub fn log(text: &[u8]) -> RxEvent {
        let len = text.len().min(255);
        let mut buf = [0u8; 255];
        buf[..len].copy_from_slice(&text[..len]);
        RxEvent::Log {
            len: len as u8,
            text: buf,
        }
    }
}

/// Bytes of a report kept in [`LiveState::raw`].
pub const RAW_BYTES: usize = 80;

/// `bridge-input` -> supervisor (triple buffer), written every report.
#[derive(Debug, Clone)]
pub struct LiveState {
    pub pad: PadState,
    /// Buttons + sticks of the INPUT payload, the 9-byte head.
    pub head: [u8; 9],
    /// The newest IMU sample in Switch units.
    pub imu_newest: [i16; 6],
    pub stalled: bool,
    /// The touchpad's contribution and curve operating point; `None` unless the mode is joystick.
    pub touch: Option<TouchLive>,
    pub raw_len: u8,
    pub raw: [u8; RAW_BYTES],
    /// Pad reports so far.
    pub reports: u64,
}

impl Default for LiveState {
    fn default() -> Self {
        LiveState {
            pad: PadState::default(),
            head: [0; 9],
            imu_newest: crate::imu::NEUTRAL_IMU,
            stalled: false,
            touch: None,
            raw_len: 0,
            raw: [0; RAW_BYTES],
            reports: 0,
        }
    }
}

impl LiveState {
    /// The raw report bytes kept.
    pub fn raw_bytes(&self) -> &[u8] {
        &self.raw[..usize::from(self.raw_len)]
    }

    /// Store `report` (cut at 80 bytes) as the raw report.
    pub fn set_raw(&mut self, report: &[u8]) {
        let n = report.len().min(RAW_BYTES);
        self.raw[..n].copy_from_slice(&report[..n]);
        self.raw_len = n as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_table_returns_the_send_time_once() {
        let t = PingTable::new();
        t.insert(1, 10.5);
        assert_eq!(t.pending(), 1);
        assert_eq!(t.take(1), Some(10.5));
        assert_eq!(t.take(1), None);
        assert_eq!(t.take(2), None);
        assert_eq!(t.take(0), None);
        assert_eq!(t.pending(), 0);
    }

    #[test]
    fn ping_table_overwrites_the_oldest_token_in_a_slot() {
        let t = PingTable::new();
        for token in 1..=200u32 {
            t.insert(token, f64::from(token));
        }
        assert!(t.pending() <= PING_SLOTS);
        for token in 1..=136u32 {
            assert_eq!(t.take(token), None, "{token} was evicted");
        }
        for token in 137..=200u32 {
            assert_eq!(t.take(token), Some(f64::from(token)), "{token}");
        }
    }

    #[test]
    fn ping_tokens_skip_zero_when_they_wrap() {
        assert_eq!(PingTable::next_token(0), 1);
        assert_eq!(PingTable::next_token(1), 2);
        assert_eq!(PingTable::next_token(u32::MAX), 1);
    }

    #[test]
    fn link_shared_packs_status_and_motors() {
        let l = LinkShared::new(3.5);
        assert_eq!(l.status(), None);
        assert_eq!(l.last_rx(), 3.5);
        l.push_status(4, 0x21);
        l.push_status(2, 0xF0);
        assert_eq!(
            l.status(),
            Some(StatusSnapshot {
                state: 2,
                leds: 0xF0,
                count: 2
            })
        );
        assert_eq!(l.status_count(), 2);
        l.set_motors(200, 50);
        assert_eq!(l.motors(), (200, 50));
        l.set_motors(0, 0);
        assert_eq!(l.motors(), (0, 0));
        assert!(!l.has_error());
        l.set_error();
        assert!(l.has_error());
    }

    #[test]
    fn status_count_wraps_without_returning_to_zero() {
        let l = LinkShared::new(0.0);
        l.status
            .store(u32::from(u16::MAX) << 16 | 4, Ordering::Relaxed);
        l.push_status(4, 1);
        assert_eq!(l.status().map(|s| s.count), Some(1));
    }

    #[test]
    fn control_frames_fit_in_16_bytes() {
        let f = procon_protocol::encode_config(1, 8);
        let InputCtl::Frame { len, bytes } = InputCtl::frame(&f).unwrap() else {
            panic!("not a frame");
        };
        assert_eq!(&bytes[..usize::from(len)], &f);
        assert!(InputCtl::frame(&[0; 17]).is_none());
    }

    #[test]
    fn log_events_and_live_raw_cut_long_input() {
        let RxEvent::Log { len, text } = RxEvent::log(&[b'x'; 300]) else {
            panic!("not a log");
        };
        assert_eq!(len, 255);
        assert!(text.iter().all(|b| *b == b'x'));
        let mut live = LiveState::default();
        live.set_raw(&[7; 100]);
        assert_eq!(live.raw_bytes().len(), RAW_BYTES);
        live.set_raw(&[1, 2, 3]);
        assert_eq!(live.raw_bytes(), &[1, 2, 3]);
    }

    #[test]
    fn report_sample_first_interval_is_none() {
        let first = ReportSample {
            interval: ReportSample::NO_INTERVAL,
            proc: 0.0001,
        };
        assert_eq!(first.interval_opt(), None);
        assert_eq!(
            ReportSample {
                interval: 0.004,
                proc: 0.0
            }
            .interval_opt(),
            Some(0.004)
        );
    }

    #[test]
    fn monotonic_clock_moves_forward() {
        let c = MonotonicClock::new();
        let a = c.now();
        let b = c.now();
        assert!(a >= 0.0 && b >= a);
    }
}
