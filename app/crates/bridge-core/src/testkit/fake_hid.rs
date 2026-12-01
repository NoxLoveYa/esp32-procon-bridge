//! `FakeHid`: a port of the `FakeHid` of the Python bridge's tests, a HID device with hidapi 0.15 read semantics
//! on the virtual clock, plus `FakeHidBackend` (what `hid.enumerate()` and `hid.device()` were
//! monkeypatched to in the Python tests).
//!
//! `times` are the absolute clock times at which the pad produces its reports (the OS queues them):
//! - `read(buf, timeout > 0)` waits up to the timeout for the next report;
//! - `read(buf, 0)`, non-blocking: returns 0 bytes at once when nothing is queued;
//! - `read(buf, 0)`, BLOCKING (hidapi's default until non-blocking mode is set): waits for the next
//!   report however long that takes;
//! - the pad is "unplugged" (`PadLost`) once the clock reaches `end`.
//!
//! A `FakeHid` is a handle: clones share state, so a test keeps one while the pump owns the boxed other
//! and inspects the writes and feature requests afterwards.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::hid::{HidBackend, HidEntry};
use crate::io::{Clock, HidPort, PadLost};
use crate::testkit::reports::{CalReport, DsReport};
use crate::testkit::VirtualClock;

type MakeReport = Box<dyn Fn(usize) -> Vec<u8> + Send>;
type Features = Box<dyn Fn(u8, usize) -> Result<Vec<u8>, PadLost> + Send>;

struct State {
    times: Vec<f64>,
    next: usize,
    make: MakeReport,
    end: f64,
    features: Features,
    blocking: bool,
    fail_writes: bool,
    writes: Vec<Vec<u8>>,
    feature_requests: Vec<(u8, usize)>,
    read_timeouts: Vec<i32>,
}

#[derive(Clone)]
pub struct FakeHid {
    clock: Arc<VirtualClock>,
    state: Arc<Mutex<State>>,
}

impl FakeHid {
    /// A DualSense-style pad producing `make(i)` at each of `times`. Defaults: resting report with the
    /// accelerometer at 1 G on Y, flat calibration, unplugged 0.1 s after the last report.
    pub fn new(clock: &Arc<VirtualClock>, times: Vec<f64>) -> FakeHid {
        let end = times.last().map_or(clock.now() + 1.0, |t| t + 0.1);
        FakeHid {
            clock: Arc::clone(clock),
            state: Arc::new(Mutex::new(State {
                times,
                next: 0,
                make: Box::new(|_| {
                    DsReport {
                        accel: [0, 8192, 0],
                        ..Default::default()
                    }
                    .build()
                }),
                end,
                features: Box::new(|id, len| {
                    Ok(CalReport {
                        report_id: id,
                        length: len,
                        ..Default::default()
                    }
                    .build())
                }),
                blocking: true,
                fail_writes: false,
                writes: Vec::new(),
                feature_requests: Vec::new(),
                read_timeouts: Vec::new(),
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The report for index `i`.
    pub fn make(self, make: impl Fn(usize) -> Vec<u8> + Send + 'static) -> Self {
        self.lock().make = Box::new(make);
        self
    }

    /// Unplug at clock time `end`.
    pub fn end(self, end: f64) -> Self {
        self.lock().end = end;
        self
    }

    /// What a feature report request answers (`Err` = the read failed).
    pub fn features(
        self,
        f: impl Fn(u8, usize) -> Result<Vec<u8>, PadLost> + Send + 'static,
    ) -> Self {
        self.lock().features = Box::new(f);
        self
    }

    /// A device that serves no calibration report (what Windows says for feature 0x05 on the Omega).
    pub fn without_features(self) -> Self {
        self.features(|_, _| Err(PadLost("read error".to_string())))
    }

    /// The output reports written so far.
    pub fn writes(&self) -> Vec<Vec<u8>> {
        self.lock().writes.clone()
    }

    /// `(left, right)` motor values of every DualSense rumble report (0x02) written so far.
    pub fn rumble_writes(&self) -> Vec<(u8, u8)> {
        self.lock()
            .writes
            .iter()
            .filter(|r| r.first() == Some(&0x02))
            .map(|r| (r[4], r[3]))
            .collect()
    }

    /// `(report id, length)` of every feature report asked for.
    pub fn feature_requests(&self) -> Vec<(u8, usize)> {
        self.lock().feature_requests.clone()
    }

    /// The `timeout_ms` of every read so far.
    pub fn read_timeouts(&self) -> Vec<i32> {
        self.lock().read_timeouts.clone()
    }

    /// The device is still in hidapi's default blocking mode.
    pub fn is_blocking(&self) -> bool {
        self.lock().blocking
    }

    /// Reports handed out so far.
    pub fn reports_read(&self) -> usize {
        self.lock().next
    }

    /// Make every output write fail (`PadLost`), like a pad that refuses output reports.
    pub fn fail_writes(&self, fail: bool) {
        self.lock().fail_writes = fail;
    }
}

enum Step {
    /// A report is due now.
    Ready,
    /// Advance the clock by this much, then a report is due.
    WaitThenReady(f64),
    /// Advance the clock by this much and report a timeout.
    Timeout(f64),
    /// Block until the pad is unplugged.
    Unplug(f64),
    /// Nothing queued, non-blocking: 0 bytes.
    Empty,
}

impl HidPort for FakeHid {
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, PadLost> {
        let now = self.clock.now();
        let step = {
            let mut s = self.lock();
            s.read_timeouts.push(timeout_ms);
            if now >= s.end {
                return Err(PadLost("device unplugged".to_string()));
            }
            let due = s.times.get(s.next).copied();
            match due {
                Some(d) if d <= now => Step::Ready,
                Some(d) if timeout_ms > 0 && d - now <= f64::from(timeout_ms) / 1000.0 => {
                    Step::WaitThenReady(d - now)
                }
                _ if timeout_ms > 0 => Step::Timeout(f64::from(timeout_ms) / 1000.0),
                Some(d) if s.blocking => Step::WaitThenReady(d - now),
                None if s.blocking => Step::Unplug(s.end - now),
                _ => Step::Empty,
            }
        };
        // The state lock is not held while time moves: a clock hook may look at this device.
        match step {
            Step::Ready => {}
            Step::WaitThenReady(dt) => self.clock.advance(dt),
            Step::Timeout(dt) => {
                self.clock.advance(dt);
                return Ok(0);
            }
            Step::Unplug(dt) => {
                self.clock.advance(dt);
                return Err(PadLost("device unplugged".to_string()));
            }
            Step::Empty => return Ok(0),
        }
        let mut s = self.lock();
        let report = (s.make)(s.next);
        s.next += 1;
        let n = report.len().min(buf.len());
        buf[..n].copy_from_slice(&report[..n]);
        Ok(n)
    }

    fn write(&mut self, report: &[u8]) -> Result<usize, PadLost> {
        let mut s = self.lock();
        if s.fail_writes {
            return Err(PadLost("write refused".to_string()));
        }
        s.writes.push(report.to_vec());
        Ok(report.len())
    }

    /// A report that is already due, without moving the clock; not recorded in `read_timeouts`.
    fn read_queued(&mut self, buf: &mut [u8]) -> Result<usize, PadLost> {
        let now = self.clock.now();
        let mut s = self.lock();
        if now >= s.end {
            return Err(PadLost("device unplugged".to_string()));
        }
        match s.times.get(s.next).copied() {
            Some(d) if d <= now => {
                let report = (s.make)(s.next);
                s.next += 1;
                let n = report.len().min(buf.len());
                buf[..n].copy_from_slice(&report[..n]);
                Ok(n)
            }
            _ => Ok(0),
        }
    }

    fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, PadLost> {
        let mut s = self.lock();
        let (id, len) = (buf.first().copied().unwrap_or(0), buf.len());
        s.feature_requests.push((id, len));
        let report = (s.features)(id, len)?;
        let n = report.len().min(buf.len());
        buf[..n].copy_from_slice(&report[..n]);
        Ok(n)
    }
}

/// `hid.enumerate()` and `hid.device()` of the Python tests: a fixed entry list and the devices behind
/// the paths.
#[derive(Default)]
pub struct FakeHidBackend {
    pub entries: Vec<HidEntry>,
    devices: HashMap<String, FakeHid>,
    unopenable: HashSet<String>,
    /// Paths opened so far, in order.
    pub opened: Vec<String>,
}

impl FakeHidBackend {
    pub fn new(entries: Vec<HidEntry>) -> Self {
        FakeHidBackend {
            entries,
            ..Default::default()
        }
    }

    /// The device behind `path`.
    pub fn with_device(mut self, path: &str, dev: FakeHid) -> Self {
        self.devices.insert(path.to_string(), dev);
        self
    }

    /// `path` fails to open (another program holds it).
    pub fn with_unopenable(mut self, path: &str) -> Self {
        self.unopenable.insert(path.to_string());
        self
    }
}

impl HidBackend for FakeHidBackend {
    fn enumerate(&mut self) -> Result<Vec<HidEntry>, String> {
        Ok(self.entries.clone())
    }

    fn open(&mut self, entry: &HidEntry) -> Result<Box<dyn HidPort>, PadLost> {
        self.opened.push(entry.path.clone());
        if self.unopenable.contains(&entry.path) {
            return Err(PadLost(format!(
                "cannot open {}: access denied",
                entry.path
            )));
        }
        match self.devices.get(&entry.path) {
            Some(dev) => Ok(Box::new(dev.clone())),
            None => Err(PadLost(format!("no such device {}", entry.path))),
        }
    }
}
