//! `FakeSerial` + `FakeEsp` (captures writes, answers COMMAND 0x02 with STATUS, COMMAND 0x01 by moving to
//! state 1, PING with PONG, CONFIG with a `cfg ...` LOG, scripted drops). It stands behind the same
//! [`FrameWriter`] and [`ByteReader`] traits as the real link, so the RX thread, the pump and the
//! supervisor run unchanged against it. No port is ever opened.
//!
//! The ESP32 side follows the firmware (`docs/PROTOCOL.md`): STATUS once per second after its boot, and at
//! once when asked; PONG for every PING; one `cfg` LOG per CONFIG frame. Time is the clock's: attach a
//! [`VirtualClock`] and the periodic STATUS follows it ([`FakeSerial::attach`]); otherwise call
//! [`FakeSerial::tick`].
//!
//! Also here, because they fake "what the OS lists": [`FakePorts`] (a [`PortLister`]), [`FakeLinks`] (a
//! [`LinkOpener`] with busy and missing ports) and [`SharedHid`] (a [`HidBackend`] whose pads can be
//! plugged and unplugged while the supervisor owns it).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use procon_protocol::{
    encode_frame_vec, encode_info, key_by_id, FrameDecoder, Info, Stats, CFG_RESET, CFG_SNIFF,
    CMD_INFO, CMD_PAIR, CMD_STATUS, IMPL_C, IMPL_RUST, INFO_MAX_FRAME_LEN, T_COMMAND, T_CONFIG,
    T_INPUT, T_LOG, T_PING, T_PONG, T_RUMBLE, T_STATS, T_STATUS,
};

use crate::discovery::{PortEntry, PortLister};
use crate::hid::{HidBackend, HidEntry};
use crate::io::{ByteReader, Clock, FrameWriter, HidPort, LinkLost, PadLost};
use crate::link::{LinkCloser, LinkCounters, LinkOpener, OpenError, OpenedLink};
use crate::testkit::fake_hid::{FakeHid, FakeHidBackend};
use crate::testkit::VirtualClock;

/// A frame the PC wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenFrame {
    /// Clock time of the write.
    pub at: u64,
    pub ftype: u8,
    pub payload: Vec<u8>,
}

impl WrittenFrame {
    pub fn time(&self) -> f64 {
        f64::from_bits(self.at)
    }
}

/// What a firmware of protocol revision 2 says in its INFO frame (`docs/PROTOCOL.md` 0x25).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeInfo {
    pub implementation: u8,
    pub version: [u8; 3],
    pub build_flags: u8,
    pub capabilities: u16,
    pub chip_revision: u16,
    pub bd_addr: [u8; 6],
    pub board_id: String,
    pub build_tag: String,
}

impl FakeInfo {
    /// The C firmware 0.3.0 on an `esp32-devkit`: the example frame of `docs/PROTOCOL.md`.
    pub fn c_030() -> FakeInfo {
        FakeInfo {
            implementation: IMPL_C,
            version: [0, 3, 0],
            build_flags: 0,
            capabilities: procon_protocol::CAP_CLASSIC_HID,
            chip_revision: 301,
            bd_addr: [0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21],
            board_id: "esp32-devkit".to_string(),
            build_tag: String::new(),
        }
    }

    /// The Rust firmware 0.4.0 (the other example frame).
    pub fn rust_040() -> FakeInfo {
        FakeInfo {
            implementation: IMPL_RUST,
            version: [0, 4, 0],
            build_tag: "8950b84".to_string(),
            ..FakeInfo::c_030()
        }
    }

    /// The whole INFO frame (`A5 5A 25 len payload crc`).
    pub fn frame(&self) -> Vec<u8> {
        let mut info = Info::new(
            self.implementation,
            self.version,
            self.chip_revision,
            self.bd_addr,
            &self.board_id,
            &self.build_tag,
        );
        info.build_flags = self.build_flags;
        info.capabilities = self.capabilities;
        let mut out = [0u8; INFO_MAX_FRAME_LEN];
        let n = encode_info(&info, &mut out).expect("a valid INFO");
        out[..n].to_vec()
    }
}

/// What the scripted ESP32 does.
#[derive(Debug, Clone)]
pub struct EspScript {
    /// What COMMAND 0x03 gets: an INFO frame. `None` is a legacy firmware (0.2.x): it logs
    /// `command: unknown 0x03` and sends no INFO.
    pub info: Option<FakeInfo>,
    /// The firmware has booted at this clock time; before it nothing is sent and nothing answered.
    pub boot_at: f64,
    /// STATUS state and LED byte it reports.
    pub state: u8,
    pub leds: u8,
    /// Seconds between the periodic STATUS frames; `None` = never (only on request).
    pub status_period: Option<f64>,
    /// COMMAND 0x01 number that moves it to state 1; `None` = it never enters pairing.
    pub pairs_needed: Option<u32>,
    /// Answer CONFIG with a `cfg` LOG.
    pub reply_config: bool,
    /// The highest value of key 0x04 (sniff) the firmware accepts: 2 (auto) since 0.5.1, 1 before.
    pub sniff_max: u16,
    /// Answer PING with PONG.
    pub answer_pings: bool,
    /// A board with no bridge firmware: never sends a byte.
    pub silent: bool,
}

impl Default for EspScript {
    fn default() -> Self {
        EspScript {
            info: Some(FakeInfo::c_030()),
            boot_at: f64::NEG_INFINITY,
            state: 3,
            leds: 0,
            status_period: Some(1.0),
            pairs_needed: None,
            reply_config: true,
            sniff_max: 2,
            answer_pings: true,
            silent: false,
        }
    }
}

struct State {
    to_pc: VecDeque<u8>,
    written: Vec<u8>,
    frames: Vec<WrittenFrame>,
    decoder: FrameDecoder,
    script: EspScript,
    next_status: f64,
    pair_sends: Vec<f64>,
    write_error: Option<String>,
    read_error: Option<String>,
    chunk_limit: Option<usize>,
    /// The RX thread is inside `read` with nothing left to read (it has processed every byte so far).
    reader_waiting: bool,
    /// An RX thread has called `read` and not been told to stop.
    reader_active: bool,
}

struct Inner {
    state: Mutex<State>,
    cv: Condvar,
    clock: Arc<dyn Clock>,
    closing: Arc<AtomicBool>,
    reads: AtomicUsize,
}

/// A serial port with a scripted ESP32 behind it. Cloning gives another handle to the same port.
#[derive(Clone)]
pub struct FakeSerial {
    inner: Arc<Inner>,
}

impl FakeSerial {
    /// A booted ESP32 in state 3 (handshake) that answers everything.
    pub fn new(clock: Arc<dyn Clock>) -> FakeSerial {
        FakeSerial {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    to_pc: VecDeque::new(),
                    written: Vec::new(),
                    frames: Vec::new(),
                    decoder: FrameDecoder::new(),
                    script: EspScript::default(),
                    next_status: f64::NEG_INFINITY,
                    pair_sends: Vec::new(),
                    write_error: None,
                    read_error: None,
                    chunk_limit: None,
                    reader_waiting: false,
                    reader_active: false,
                }),
                cv: Condvar::new(),
                clock,
                closing: Arc::new(AtomicBool::new(false)),
                reads: AtomicUsize::new(0),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Change the script (builder style or mid-test).
    pub fn script(&self, f: impl FnOnce(&mut EspScript)) -> &Self {
        let mut s = self.lock();
        f(&mut s.script);
        // The periodic STATUS restarts from the (possibly new) boot time.
        s.next_status = s.script.boot_at;
        drop(s);
        self.tick();
        self
    }

    /// The firmware boots `seconds` from now (its first STATUS goes out then).
    pub fn boots_in(self, seconds: f64) -> Self {
        let at = self.inner.clock.now() + seconds;
        self.script(|s| s.boot_at = at);
        self
    }

    pub fn state(self, state: u8, leds: u8) -> Self {
        self.script(|s| {
            s.state = state;
            s.leds = leds;
        });
        self
    }

    /// Enter pairing on the `n`-th COMMAND 0x01.
    pub fn pairs_on(self, n: u32) -> Self {
        self.script(|s| s.pairs_needed = Some(n));
        self
    }

    pub fn silent(self) -> Self {
        self.script(|s| s.silent = true);
        self
    }

    /// A firmware of protocol 1 (0.2.x): COMMAND 0x03 is "unknown", nothing answers it.
    pub fn legacy(self) -> Self {
        self.script(|s| s.info = None);
        self
    }

    /// The firmware reports this INFO.
    pub fn with_info(self, info: FakeInfo) -> Self {
        self.script(|s| s.info = Some(info));
        self
    }

    /// The Rust firmware 0.4.0.
    pub fn rust_firmware(self) -> Self {
        self.with_info(FakeInfo::rust_040())
    }

    /// The boot INFO the firmware sends on its own (after the neutral RUMBLE, before the boot LOG), if any.
    pub fn send_boot_info(&self) {
        let info = self.lock().script.info.clone();
        if let Some(info) = info {
            self.send_raw(&info.frame());
        }
    }

    pub fn no_config_replies(self) -> Self {
        self.script(|s| s.reply_config = false);
        self
    }

    /// A firmware before 0.5.1: key 0x04 takes 0 and 1, and rejects 2 (auto).
    pub fn without_sniff_auto(self) -> Self {
        self.script(|s| s.sniff_max = 1);
        self
    }

    /// Run the periodic STATUS from `clock`'s advances.
    pub fn attach(self, clock: &VirtualClock) -> Self {
        let me = self.clone();
        clock.add_hook(move || me.tick());
        self
    }

    /// The periodic part of the ESP32: a STATUS when one is due.
    pub fn tick(&self) {
        let now = self.inner.clock.now();
        let mut s = self.lock();
        if s.script.silent || now < s.script.boot_at {
            return;
        }
        let Some(period) = s.script.status_period else {
            return;
        };
        let mut sent = false;
        while now >= s.next_status {
            let payload = [s.script.state, s.script.leds];
            push_frame(&mut s, T_STATUS, &payload);
            s.next_status = if s.next_status.is_finite() {
                s.next_status + period
            } else {
                now + period
            };
            sent = true;
        }
        drop(s);
        if sent {
            self.inner.cv.notify_all();
        }
    }

    // ---- what the ESP32 sends on its own

    pub fn send_frame(&self, ftype: u8, payload: &[u8]) {
        let mut s = self.lock();
        push_frame(&mut s, ftype, payload);
        drop(s);
        self.inner.cv.notify_all();
    }

    pub fn send_status(&self, state: u8, leds: u8) {
        self.send_frame(T_STATUS, &[state, leds]);
    }

    pub fn send_log(&self, text: &str) {
        self.send_frame(T_LOG, text.as_bytes());
    }

    /// A 26-byte STATS frame.
    pub fn send_stats(&self, s: &Stats) {
        let f = [
            s.accepted,
            s.refused,
            s.inputs,
            s.wait_avg_us,
            s.wait_max_us,
            s.enq_avg_us,
            s.enq_max_us,
            s.sniff_slots,
            s.gap_ms,
            s.mode,
            s.gyro,
            s.allow_sniff,
            s.eff_gap_ms,
        ];
        let payload: Vec<u8> = f.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.send_frame(T_STATS, &payload);
    }

    /// RUMBLE with the same 4 bytes for both actuators.
    pub fn send_rumble(&self, actuator: [u8; 4]) {
        let mut p = actuator.to_vec();
        p.extend(actuator);
        self.send_frame(T_RUMBLE, &p);
    }

    /// Raw bytes on the wire (boot-ROM text, garbage).
    pub fn send_raw(&self, bytes: &[u8]) {
        let mut s = self.lock();
        s.to_pc.extend(bytes);
        drop(s);
        self.inner.cv.notify_all();
    }

    /// The reader hands the PC at most `n` bytes per read (frames arrive in pieces).
    pub fn chunked(self, n: usize) -> Self {
        self.lock().chunk_limit = Some(n);
        self
    }

    // ---- scripted failures

    /// Every write fails from now on (`WriteFile` after the board was unplugged).
    pub fn fail_writes(&self, why: &str) {
        self.lock().write_error = Some(why.to_string());
    }

    /// Every read fails from now on.
    pub fn fail_reads(&self, why: &str) {
        self.lock().read_error = Some(why.to_string());
        self.inner.cv.notify_all();
    }

    /// The board was unplugged: reads and writes both fail.
    pub fn unplug(&self) {
        self.fail_writes("device removed");
        self.fail_reads("device removed");
    }

    // ---- what the PC wrote

    /// Every frame the PC wrote, in order.
    pub fn frames(&self) -> Vec<WrittenFrame> {
        self.lock().frames.clone()
    }

    pub fn frames_of(&self, ftype: u8) -> Vec<WrittenFrame> {
        self.frames()
            .into_iter()
            .filter(|f| f.ftype == ftype)
            .collect()
    }

    /// Everything written, as bytes.
    pub fn written(&self) -> Vec<u8> {
        self.lock().written.clone()
    }

    /// `(key, value)` of every CONFIG frame, in order.
    pub fn config_frames(&self) -> Vec<(u8, u16)> {
        self.frames_of(T_CONFIG)
            .iter()
            .map(|f| {
                (
                    f.payload[0],
                    u16::from_le_bytes([f.payload[1], f.payload[2]]),
                )
            })
            .collect()
    }

    /// Clock times of the COMMAND 0x01 frames.
    pub fn pair_sends(&self) -> Vec<f64> {
        self.lock().pair_sends.clone()
    }

    /// COMMAND 0x02 frames written.
    pub fn status_requests(&self) -> usize {
        self.frames_of(T_COMMAND)
            .iter()
            .filter(|f| f.payload == [CMD_STATUS])
            .count()
    }

    /// COMMAND 0x03 frames written (INFO requests).
    pub fn info_requests(&self) -> usize {
        self.frames_of(T_COMMAND)
            .iter()
            .filter(|f| f.payload == [CMD_INFO])
            .count()
    }

    pub fn input_count(&self) -> usize {
        self.frames_of(T_INPUT).len()
    }

    pub fn ping_count(&self) -> usize {
        self.frames_of(T_PING).len()
    }

    /// How many reads the RX thread has made.
    pub fn reads(&self) -> usize {
        self.inner.reads.load(Ordering::Relaxed)
    }

    /// Wait (real time, at most 2 s) until the RX thread has taken and processed every byte the ESP32
    /// has sent so far. Tests that drive a virtual clock call it between steps, so a reply the fake sent
    /// "instantly" is also seen instantly by the supervisor. Returns at once when no RX thread runs.
    pub fn settle_rx(&self) {
        let start = std::time::Instant::now();
        loop {
            {
                let s = self.lock();
                // No reader: nothing will take the bytes, do not wait for it.
                if !s.reader_active || (s.to_pc.is_empty() && s.reader_waiting) {
                    return;
                }
            }
            if start.elapsed() > Duration::from_secs(2) {
                return;
            }
            std::thread::sleep(Duration::from_micros(100));
        }
    }

    /// Bytes the ESP32 sent that the PC has not read yet.
    pub fn unread(&self) -> usize {
        self.lock().to_pc.len()
    }

    /// The link was closed by the PC side ([`LinkCloser::close`]).
    pub fn closed_by_pc(&self) -> bool {
        self.inner.closing.load(Ordering::Acquire)
    }

    /// A fresh [`OpenedLink`] on this port: what `open_link` returns for a real one. The closing flag
    /// resets, so a replugged board can be opened again.
    pub fn open_link(&self) -> OpenedLink {
        self.inner.closing.store(false, Ordering::Release);
        let closing = Arc::new(AtomicBool::new(false));
        let me = self.clone();
        // The flag is per open: the reader polls this one, the fake mirrors it for `closed_by_pc`.
        let flag = Arc::clone(&closing);
        let inner = Arc::clone(&self.inner);
        let counters = Arc::new(LinkCounters::new());
        OpenedLink {
            writer: Box::new(FakeWriter {
                serial: self.clone(),
            }),
            reader: Box::new(FakeReader {
                serial: me,
                closing: Arc::clone(&closing),
            }),
            closer: LinkCloser::new(flag, move || {
                inner.closing.store(true, Ordering::Release);
                inner.cv.notify_all();
            }),
            counters,
        }
    }
}

fn push_frame(s: &mut State, ftype: u8, payload: &[u8]) {
    let frame = encode_frame_vec(ftype, payload).expect("frame fits");
    s.to_pc.extend(frame);
}

/// The PC wrote `bytes`: record them, decode them like the firmware, react.
fn on_write(serial: &FakeSerial, bytes: &[u8]) -> Result<(), LinkLost> {
    let now = serial.inner.clock.now();
    let mut s = serial.lock();
    if let Some(e) = &s.write_error {
        return Err(LinkLost(e.clone()));
    }
    s.written.extend_from_slice(bytes);
    let mut seen: Vec<(u8, Vec<u8>)> = Vec::new();
    s.decoder
        .feed(bytes, now, |t, p| seen.push((t, p.to_vec())));
    let mut replied = false;
    for (ftype, payload) in seen {
        s.frames.push(WrittenFrame {
            at: now.to_bits(),
            ftype,
            payload: payload.clone(),
        });
        if s.script.silent || now < s.script.boot_at {
            continue;
        }
        match ftype {
            T_COMMAND if payload == [CMD_STATUS] => {
                let p = [s.script.state, s.script.leds];
                push_frame(&mut s, T_STATUS, &p);
                replied = true;
            }
            T_COMMAND if payload == [CMD_INFO] => {
                match s.script.info.clone() {
                    Some(info) => s.to_pc.extend(info.frame()),
                    None => push_frame(&mut s, T_LOG, b"command: unknown 0x03"),
                }
                replied = true;
            }
            T_COMMAND if payload == [CMD_PAIR] => {
                s.pair_sends.push(now);
                if s.script
                    .pairs_needed
                    .is_some_and(|n| s.pair_sends.len() as u32 >= n)
                {
                    s.script.state = 1;
                    let p = [s.script.state, s.script.leds];
                    push_frame(&mut s, T_STATUS, &p);
                    replied = true;
                }
            }
            T_PING if s.script.answer_pings && payload.len() == 4 => {
                let mut p = payload.clone();
                p.extend(((now * 1e6) as u64 as u32).to_le_bytes());
                push_frame(&mut s, T_PONG, &p);
                replied = true;
            }
            T_CONFIG if s.script.reply_config && payload.len() == 3 => {
                let key = payload[0];
                let value = u16::from_le_bytes([payload[1], payload[2]]);
                let text = if key == CFG_RESET {
                    "cfg 0xFF reset: gap=8 mode=0 gyro=1 sniff=0".to_string()
                } else if key_by_id(key).is_some_and(|k| {
                    k.contains(value) && (key != CFG_SNIFF || value <= s.script.sniff_max)
                }) {
                    format!("cfg 0x{key:02X}={value}")
                } else {
                    format!("cfg 0x{key:02X} rejected")
                };
                push_frame(&mut s, T_LOG, text.as_bytes());
                replied = true;
            }
            _ => {}
        }
    }
    drop(s);
    if replied {
        serial.inner.cv.notify_all();
    }
    Ok(())
}

/// The write half: a [`FrameWriter`] that records and answers.
pub struct FakeWriter {
    serial: FakeSerial,
}

impl FrameWriter for FakeWriter {
    fn write(&mut self, bytes: &[u8]) -> Result<(), LinkLost> {
        on_write(&self.serial, bytes)
    }
}

/// The read half: blocks up to 50 ms of real time for bytes, like the real link's read timeout.
pub struct FakeReader {
    serial: FakeSerial,
    closing: Arc<AtomicBool>,
}

impl ByteReader for FakeReader {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, LinkLost> {
        let inner = &self.serial.inner;
        inner.reads.fetch_add(1, Ordering::Relaxed);
        let mut s = inner.state.lock().unwrap_or_else(|e| e.into_inner());
        s.reader_active = true;
        s.reader_waiting = false;
        loop {
            if self.closing.load(Ordering::Acquire) {
                s.reader_active = false;
                return Err(LinkLost("serial link closed".to_string()));
            }
            if let Some(e) = &s.read_error {
                let e = LinkLost(e.clone());
                s.reader_active = false;
                return Err(e);
            }
            if !s.to_pc.is_empty() {
                let n = buf
                    .len()
                    .min(s.to_pc.len())
                    .min(s.chunk_limit.unwrap_or(usize::MAX));
                for slot in buf.iter_mut().take(n) {
                    *slot = s.to_pc.pop_front().unwrap_or(0);
                }
                return Ok(n);
            }
            s.reader_waiting = true;
            let (guard, timeout) = inner
                .cv
                .wait_timeout(s, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner());
            s = guard;
            if timeout.timed_out() && s.to_pc.is_empty() {
                if self.closing.load(Ordering::Acquire) {
                    s.reader_active = false;
                    return Err(LinkLost("serial link closed".to_string()));
                }
                // still "waiting": a timeout read returns 0 and the next call waits again
                return Ok(0);
            }
            s.reader_waiting = false;
        }
    }
}

// ------------------------------------------------------------ OS-level fakes

/// The serial ports "Windows lists": shared, so a test plugs and unplugs boards while the supervisor
/// owns the lister.
#[derive(Clone, Default)]
pub struct FakePorts {
    ports: Arc<Mutex<Vec<PortEntry>>>,
}

impl FakePorts {
    pub fn new() -> Self {
        FakePorts::default()
    }

    pub fn plug(&self, entry: PortEntry) {
        let mut p = self.ports.lock().unwrap_or_else(|e| e.into_inner());
        p.retain(|e| e.name != entry.name);
        p.push(entry);
    }

    pub fn unplug(&self, name: &str) {
        self.ports
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| e.name != name);
    }

    /// A CP2102 board on `name` (VID:PID 10C4:EA60).
    pub fn cp210x(name: &str) -> PortEntry {
        PortEntry {
            name: name.to_string(),
            vid: Some(0x10C4),
            pid: Some(0xEA60),
            serial: Some("0001".to_string()),
            manufacturer: Some("Silicon Labs".to_string()),
            product: Some("Silicon Labs CP210x USB to UART Bridge".to_string()),
        }
    }
}

impl PortLister for FakePorts {
    fn list(&mut self) -> Result<Vec<PortEntry>, String> {
        Ok(self.ports.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }
}

enum PortBehavior {
    Serial(FakeSerial),
    Busy,
}

/// What opening each port name does. Shared like [`FakePorts`].
#[derive(Clone, Default)]
pub struct FakeLinks {
    ports: Arc<Mutex<HashMap<String, PortBehavior>>>,
    opens: Arc<Mutex<Vec<String>>>,
}

impl FakeLinks {
    pub fn new() -> Self {
        FakeLinks::default()
    }

    /// Opening `name` gives a link to `serial`.
    pub fn attach(&self, name: &str, serial: &FakeSerial) {
        self.ports
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.to_string(), PortBehavior::Serial(serial.clone()));
    }

    /// Another program holds `name`: opening it is `PortBusy`.
    pub fn set_busy(&self, name: &str) {
        self.ports
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.to_string(), PortBehavior::Busy);
    }

    /// `name` is gone: opening it is `NotFound`.
    pub fn remove(&self, name: &str) {
        self.ports
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(name);
    }

    /// How many times `name` was opened (successfully or not).
    pub fn open_count(&self, name: &str) -> usize {
        self.opens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|n| *n == name)
            .count()
    }
}

impl LinkOpener for FakeLinks {
    fn open(&mut self, port: &str) -> Result<OpenedLink, OpenError> {
        self.opens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(port.to_string());
        match self
            .ports
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(port)
        {
            Some(PortBehavior::Serial(s)) => Ok(s.open_link()),
            Some(PortBehavior::Busy) => Err(OpenError::PortBusy {
                port: port.to_string(),
            }),
            None => Err(OpenError::NotFound {
                port: port.to_string(),
            }),
        }
    }
}

/// A [`HidBackend`] that tests can plug pads into after the supervisor took ownership.
#[derive(Clone, Default)]
pub struct SharedHid {
    inner: Arc<Mutex<FakeHidBackend>>,
    unopenable: Arc<Mutex<HashSet<String>>>,
}

impl SharedHid {
    pub fn new() -> Self {
        SharedHid::default()
    }

    fn lock(&self) -> MutexGuard<'_, FakeHidBackend> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Plug a pad: it is listed and `dev` is what opening its path gives.
    pub fn plug(&self, entry: HidEntry, dev: &FakeHid) {
        let mut g = self.lock();
        let backend = std::mem::take(&mut *g);
        *g = backend.with_device(&entry.path, dev.clone());
        g.entries.retain(|e| e.path != entry.path);
        g.entries.push(entry);
    }

    pub fn unplug(&self, path: &str) {
        self.lock().entries.retain(|e| e.path != path);
    }

    /// Paths opened so far.
    pub fn opened(&self) -> Vec<String> {
        self.lock().opened.clone()
    }

    /// Opening `path` is refused (another program holds it).
    pub fn set_unopenable(&self, path: &str) {
        self.unopenable
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_string());
    }
}

impl HidBackend for SharedHid {
    fn enumerate(&mut self) -> Result<Vec<HidEntry>, String> {
        self.lock().enumerate()
    }

    fn open(&mut self, entry: &HidEntry) -> Result<Box<dyn HidPort>, PadLost> {
        if self
            .unopenable
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&entry.path)
        {
            return Err(PadLost(format!(
                "cannot open {}: access denied",
                entry.path
            )));
        }
        self.lock().open(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::MonotonicClock;
    use procon_protocol::{encode_command, encode_config, encode_ping};

    fn clock() -> Arc<VirtualClock> {
        Arc::new(VirtualClock::new())
    }

    fn read_all(l: &mut OpenedLink) -> Vec<(u8, Vec<u8>)> {
        let mut d = FrameDecoder::new();
        let mut out = Vec::new();
        let mut buf = [0u8; 512];
        loop {
            let n = l.reader.read(&mut buf).unwrap();
            if n == 0 {
                return out;
            }
            d.feed(&buf[..n], 0.0, |t, p| out.push((t, p.to_vec())));
        }
    }

    #[test]
    fn it_answers_status_requests_pings_and_config_like_the_firmware() {
        let clk = clock();
        let esp = FakeSerial::new(clk.clone());
        let mut link = esp.open_link();
        link.writer.write(&encode_command(CMD_STATUS)).unwrap();
        link.writer.write(&encode_ping(41)).unwrap();
        link.writer.write(&encode_config(1, 8)).unwrap();
        link.writer.write(&encode_config(1, 500)).unwrap(); // out of range
        link.writer.write(&encode_config(CFG_RESET, 0)).unwrap();
        let got = read_all(&mut link);
        assert_eq!(got[0], (T_STATUS, vec![3, 0]));
        assert_eq!(got[1].0, T_PONG);
        assert_eq!(&got[1].1[..4], &41u32.to_le_bytes());
        let logs: Vec<String> = got[2..]
            .iter()
            .map(|(t, p)| {
                assert_eq!(*t, T_LOG);
                String::from_utf8(p.clone()).unwrap()
            })
            .collect();
        assert_eq!(logs[0], "cfg 0x01=8");
        assert_eq!(logs[1], "cfg 0x01 rejected");
        assert!(logs[2].starts_with("cfg 0xFF reset"));
        assert_eq!(esp.config_frames(), [(1, 8), (1, 500), (0xFF, 0)]);
    }

    #[test]
    fn it_enters_pairing_on_the_nth_pair_command_and_sends_status_each_second() {
        let clk = clock();
        let esp = FakeSerial::new(clk.clone()).pairs_on(2).attach(&clk);
        let mut link = esp.open_link();
        let first = read_all(&mut link);
        assert_eq!(
            first,
            [(T_STATUS, vec![3, 0])],
            "the booted board announces itself"
        );
        clk.advance(1.0);
        assert_eq!(read_all(&mut link).len(), 1, "one STATUS per second");
        link.writer.write(&encode_command(CMD_PAIR)).unwrap();
        assert!(
            read_all(&mut link).is_empty(),
            "state 3 until the 2nd command"
        );
        link.writer.write(&encode_command(CMD_PAIR)).unwrap();
        assert_eq!(read_all(&mut link), [(T_STATUS, vec![1, 0])]);
        assert_eq!(esp.pair_sends().len(), 2);
    }

    #[test]
    fn a_silent_or_unbooted_board_says_nothing() {
        let clk = clock();
        let esp = FakeSerial::new(clk.clone()).silent();
        let mut link = esp.open_link();
        link.writer.write(&encode_command(CMD_STATUS)).unwrap();
        assert!(read_all(&mut link).is_empty());
        let esp = FakeSerial::new(clk.clone()).boots_in(5.0).attach(&clk);
        let mut link = esp.open_link();
        link.writer.write(&encode_command(CMD_STATUS)).unwrap();
        assert!(read_all(&mut link).is_empty(), "still booting");
        clk.advance(5.0);
        assert_eq!(read_all(&mut link).len(), 1);
    }

    #[test]
    fn unplugging_fails_reads_and_writes_and_closing_wakes_the_reader() {
        let esp = FakeSerial::new(Arc::new(MonotonicClock::new()));
        let mut link = esp.open_link();
        link.writer.write(b"x").unwrap();
        esp.unplug();
        assert!(link.writer.write(b"x").is_err());
        let mut buf = [0u8; 8];
        assert!(link.reader.read(&mut buf).is_err());

        let esp = FakeSerial::new(Arc::new(MonotonicClock::new())).silent();
        let link = esp.open_link();
        let OpenedLink {
            mut reader, closer, ..
        } = link;
        let t = std::thread::spawn(move || reader.read(&mut [0u8; 8]));
        std::thread::sleep(Duration::from_millis(10));
        closer.close();
        assert!(t.join().unwrap().is_err());
        assert!(esp.closed_by_pc());
    }
}
