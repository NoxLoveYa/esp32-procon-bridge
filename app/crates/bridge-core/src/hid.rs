//! Pad discovery, opening and setup on hidapi. Port of `PadSource` and the HID half of `find_pads` in
//! the Python bridge.
//!
//! The supervisor does all of this on its own thread (opening a HID device and reading calibration can take
//! tens of milliseconds) and hands the result to `bridge-input` as `Handoff::Pad(port, setup)`. The pump
//! never calls anything here except [`HidPort::read`] and [`HidPort::write`] on the opened port.
//!
//! Layers, so that everything but the last two types runs against fakes (`testkit::fake_hid`):
//! - [`HidEntry`], [`find_pads`]: what enumeration returned, and which entries to try, best first;
//! - [`setup_pad`]: Python `_setup` over any [`HidPort`] (calibration choice, report peeking, notes);
//! - [`open_pad`]: Python `PadSource.open` over a [`HidBackend`];
//! - [`HidapiBackend`], [`HidapiPort`]: the real hidapi.

use std::ffi::CString;

use hidapi::{BusType, HidApi, HidDevice};

use crate::convert::ConvSettings;
use crate::io::{Clock, HidPort, PadLost, PadSetup};
use crate::parse::{
    guess_format, is_bluetooth_report, is_no_rumble, known_format, parse_calibration, Format,
    ImuCalibration, DS4_CALIB_BT_ID, DS4_CALIB_BT_LEN, DS4_CALIB_USB_ID, DS4_CALIB_USB_LEN,
    DS_CALIB_ID, DS_CALIB_LEN, SCUF_PC_MODE,
};

/// Largest report the pump and the setup read (Python read 128 bytes).
pub const READ_BUFFER_LEN: usize = 128;

/// How long [`setup_pad`] reads reports to find the layout or the bus, and how many it keeps.
pub const PEEK_SECONDS: f64 = 1.0;
pub const PEEK_COUNT: usize = 20;
/// `hid_read_timeout` of one peek read.
pub const PEEK_TIMEOUT_MS: i32 = 50;

/// The bus an enumeration entry reports (`hid_bus_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    Unknown,
    Usb,
    Bluetooth,
}

impl Bus {
    /// Python `bus_is_bluetooth`: `Some(true)` Bluetooth, `Some(false)` USB, `None` unknown.
    pub fn is_bluetooth(self) -> Option<bool> {
        match self {
            Bus::Bluetooth => Some(true),
            Bus::Usb => Some(false),
            Bus::Unknown => None,
        }
    }
}

impl From<BusType> for Bus {
    fn from(b: BusType) -> Bus {
        match b {
            BusType::Usb => Bus::Usb,
            BusType::Bluetooth => Bus::Bluetooth,
            _ => Bus::Unknown,
        }
    }
}

/// One HID interface as enumeration lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidEntry {
    /// The OS path, the only stable handle to open it (and what `devices.pad` stores).
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub product: Option<String>,
    pub manufacturer: Option<String>,
    pub usage_page: u16,
    pub usage: u16,
    pub bus: Bus,
}

impl HidEntry {
    pub fn vidpid(&self) -> (u16, u16) {
        (self.vid, self.pid)
    }

    /// Generic Desktop page, usage Joystick (4) or Game Pad (5).
    pub fn is_gamepad(&self) -> bool {
        self.usage_page == 1 && matches!(self.usage, 4 | 5)
    }

    /// Vendor-defined usage page (a Scuf receiver has some that never send a report).
    pub fn is_vendor_page(&self) -> bool {
        self.usage_page >= 0xFF00
    }

    /// `054C:0CE6 Wireless Controller`, the name shown for a pad (Python `PadSource.name`).
    pub fn name(&self) -> String {
        format!(
            "{:04X}:{:04X} {}",
            self.vid,
            self.pid,
            self.product.as_deref().unwrap_or("")
        )
    }
}

/// The entries to open, best first (Python `find_pads`). Without `vidpid` only known IDs and no
/// vendor-defined interfaces; with it only that ID, every interface. Gamepad usage first, otherwise
/// enumeration order.
pub fn find_pads(entries: &[HidEntry], vidpid: Option<(u16, u16)>) -> Vec<&HidEntry> {
    let mut out: Vec<&HidEntry> = entries
        .iter()
        .filter(|e| match vidpid {
            Some(id) => e.vidpid() == id,
            None => known_format(e.vid, e.pid).is_some() && !e.is_vendor_page(),
        })
        .collect();
    out.sort_by_key(|e| u8::from(!e.is_gamepad())); // stable: enumeration order within a class
    out
}

/// The Scuf receiver is plugged in but in PC mode (`1B1C:3A2A`): it is not opened, the UI hints to switch
/// it to PS5 mode (design section 7.4).
pub fn pc_mode_receiver_present(entries: &[HidEntry]) -> bool {
    entries.iter().any(|e| e.vidpid() == SCUF_PC_MODE)
}

// ------------------------------------------------------------------ setup

/// What [`setup_pad`] needs to know about the pad before it reads anything.
#[derive(Debug, Clone, Copy)]
pub struct SetupInput {
    /// The layout from the VID:PID table or the user's override; `None` = find out from the reports.
    pub format: Option<Format>,
    /// From enumeration; `None` = unknown, guessed from the reports.
    pub bus_bluetooth: Option<bool>,
    pub vid: u16,
    pub pid: u16,
    /// The device has no motors (`parse::NO_RUMBLE`).
    pub has_motors: bool,
    /// Settings the pump starts with (the user's wish for rumble is `conv.rumble`).
    pub conv: ConvSettings,
}

/// Facts about a finished setup, for the supervisor's log and the Controller card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupInfo {
    pub format: Format,
    pub bluetooth: bool,
    /// The IMU calibration came from the device (otherwise nominal scales).
    pub calibrated: bool,
    /// The layout could not be told from the reports: DualSense was assumed.
    pub layout_assumed: bool,
    pub has_motors: bool,
    /// The user's rumble wish when the pad was set up.
    pub rumble_wanted: bool,
}

impl SetupInfo {
    /// Python's `_setup` output lines, in order, for a pad called `name`.
    pub fn lines(&self, name: &str) -> Vec<String> {
        let mut out = Vec::new();
        if self.layout_assumed {
            out.push(
                "warning: cannot tell the report layout; assuming dualsense. Override the layout \
                 under Settings > Devices if the values look wrong (the raw report view shows the bytes)."
                    .to_string(),
            );
        }
        out.push(format!(
            "controller: {}  layout={}  {}  IMU calibration: {}",
            name,
            self.format,
            if self.bluetooth { "Bluetooth" } else { "USB" },
            if self.calibrated {
                "from device"
            } else {
                "nominal scales (device serves no calibration report)"
            }
        ));
        if !self.has_motors {
            out.push(
                "note: this controller has no rumble motors; no output reports are written to it"
                    .to_string(),
            );
        } else if self.rumble_wanted && self.bluetooth {
            out.push(
                "note: Bluetooth output reports are not implemented, rumble disabled".to_string(),
            );
        }
        out
    }
}

/// Read reports for up to [`PEEK_SECONDS`] (at most [`PEEK_COUNT`]); only used to find the layout or the
/// bus, so a known pad starts clean (Python `_peek_reports`).
fn peek_reports(port: &mut dyn HidPort, clock: &dyn Clock) -> Result<Vec<Vec<u8>>, PadLost> {
    let mut out = Vec::new();
    let mut buf = [0u8; READ_BUFFER_LEN];
    let end = clock.now() + PEEK_SECONDS;
    while clock.now() < end && out.len() < PEEK_COUNT {
        let n = port.read(&mut buf, PEEK_TIMEOUT_MS)?;
        if n > 0 {
            out.push(buf[..n].to_vec());
        }
    }
    Ok(out)
}

/// Python `_load_calibration`: one feature report; `None` when the device serves none or it is not
/// plausible (`from_device` false).
fn load_calibration(
    port: &mut dyn HidPort,
    format: Format,
    ds4_bluetooth: bool,
) -> Option<ImuCalibration> {
    let (id, len) = match format {
        Format::DualSense => (DS_CALIB_ID, DS_CALIB_LEN),
        Format::Ds4 if ds4_bluetooth => (DS4_CALIB_BT_ID, DS4_CALIB_BT_LEN),
        Format::Ds4 => (DS4_CALIB_USB_ID, DS4_CALIB_USB_LEN),
    };
    let mut buf = [0u8; 64];
    buf[0] = id;
    let n = port.get_feature_report(&mut buf[..len]).ok()?;
    let cal = parse_calibration(&buf[..n.min(len)], ds4_bluetooth);
    cal.from_device.then_some(cal)
}

/// Python `PadSource._setup`: pick the calibration by layout and bus, peek at reports when the layout or
/// the bus is unknown, and decide the final layout, bus and calibration. Leaves the device in blocking
/// mode (the pump only ever calls `read` with a timeout > 0). An `Err` means the pad failed while being
/// set up (Python: `OSError` in `_setup`, the candidate is skipped).
pub fn setup_pad(
    port: &mut dyn HidPort,
    clock: &dyn Clock,
    input: &SetupInput,
) -> Result<(PadSetup, SetupInfo), PadLost> {
    // The bus from enumeration is authoritative; without it guess from the reports.
    let mut bluetooth = input.bus_bluetooth.unwrap_or(false);
    let mut format = input.format;
    let mut cal: Option<ImuCalibration> = None;
    match format {
        // Reading feature 0x05 also switches a Bluetooth DualSense to full reports.
        Some(Format::DualSense) => cal = load_calibration(port, Format::DualSense, false),
        Some(Format::Ds4) if input.bus_bluetooth.is_some() => {
            cal = load_calibration(port, Format::Ds4, bluetooth);
        }
        _ => {}
    }
    // Reports are only read here to find the layout or the bus; a known pad starts clean.
    let first = if format.is_none() || input.bus_bluetooth.is_none() {
        peek_reports(port, clock)?
    } else {
        Vec::new()
    };
    let mut layout_assumed = false;
    let format = match format.take() {
        Some(f) => f,
        None => {
            let votes: Vec<Option<Format>> = first.iter().map(|r| guess_format(r)).collect();
            let ds = votes
                .iter()
                .filter(|v| **v == Some(Format::DualSense))
                .count();
            let ds4 = votes.iter().filter(|v| **v == Some(Format::Ds4)).count();
            if ds == 0 && ds4 == 0 {
                layout_assumed = true;
                Format::DualSense
            } else if ds >= ds4 {
                Format::DualSense
            } else {
                Format::Ds4
            }
        }
    };
    if input.bus_bluetooth.is_none() {
        if let Some(last) = first.last() {
            bluetooth = is_bluetooth_report(format, last);
        }
    }
    if cal.is_none() {
        cal = load_calibration(port, format, format == Format::Ds4 && bluetooth);
    }
    let calibrated = cal.is_some();
    let setup = PadSetup {
        format,
        bluetooth,
        vid: input.vid,
        pid: input.pid,
        calibration: cal.unwrap_or_default(),
        has_motors: input.has_motors,
        conv: input.conv,
    };
    let info = SetupInfo {
        format,
        bluetooth,
        calibrated,
        layout_assumed,
        has_motors: input.has_motors,
        rumble_wanted: input.conv.rumble,
    };
    Ok((setup, info))
}

// ------------------------------------------------------------------- open

/// Where HID entries come from and how a path is opened. [`HidapiBackend`] is the real one,
/// `testkit::FakeHidBackend` the fake.
pub trait HidBackend {
    /// List the HID interfaces now (re-enumerates).
    fn enumerate(&mut self) -> Result<Vec<HidEntry>, String>;
    /// Open one entry for reading (and rumble output), shared with other programs.
    fn open(&mut self, entry: &HidEntry) -> Result<Box<dyn HidPort>, PadLost>;
}

/// What the supervisor asks [`open_pad`] for.
#[derive(Debug, Clone, Default)]
pub struct PadOpenOptions {
    /// Only this VID:PID, every interface (adapters with another ID).
    pub vidpid: Option<(u16, u16)>,
    /// Force the report layout.
    pub format: Option<Format>,
    /// The saved `devices.pad` path: tried first when it is present.
    pub prefer_path: Option<String>,
    /// Settings the pump starts with.
    pub conv: ConvSettings,
}

/// A pad opened and set up, ready to be handed to the pump as `Handoff::Pad(port, setup)`.
pub struct OpenedPad {
    pub port: Box<dyn HidPort>,
    pub setup: PadSetup,
    pub info: SetupInfo,
    pub entry: HidEntry,
    /// `054C:0CE6 Wireless Controller`.
    pub name: String,
}

impl OpenedPad {
    /// The log lines of this setup (see [`SetupInfo::lines`]).
    pub fn lines(&self) -> Vec<String> {
        self.info.lines(&self.name)
    }
}

impl std::fmt::Debug for OpenedPad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenedPad")
            .field("name", &self.name)
            .field("setup", &self.setup)
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

/// Why no pad was opened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PadOpenError {
    #[error("HID enumeration failed: {0}")]
    Enumerate(String),
    /// Nothing known is plugged in.
    #[error("no controller found")]
    NotFound,
    /// Windows lists the controller but every candidate failed to open or to set up (another program
    /// holds it exclusively, or it is hidden by HidHide / DS4Windows).
    #[error("Windows lists the controller but it cannot be opened ({candidates} tried, last error: {last_error})")]
    CannotOpen {
        candidates: usize,
        last_error: String,
    },
}

/// Python `PadSource.open`: try the candidates best first; the first that opens and sets up wins.
pub fn open_pad(
    backend: &mut dyn HidBackend,
    clock: &dyn Clock,
    opts: &PadOpenOptions,
) -> Result<OpenedPad, PadOpenError> {
    let entries = backend.enumerate().map_err(PadOpenError::Enumerate)?;
    let mut candidates = find_pads(&entries, opts.vidpid);
    if let Some(path) = &opts.prefer_path {
        // stable: the saved pad first, the rest keep their order
        candidates.sort_by_key(|e| u8::from(&e.path != path));
    }
    if candidates.is_empty() {
        return Err(PadOpenError::NotFound);
    }
    let mut last_error = String::new();
    for entry in &candidates {
        let mut port = match backend.open(entry) {
            Ok(p) => p,
            Err(e) => {
                last_error = e.0;
                continue;
            }
        };
        let input = SetupInput {
            format: opts.format.or_else(|| known_format(entry.vid, entry.pid)),
            bus_bluetooth: entry.bus.is_bluetooth(),
            vid: entry.vid,
            pid: entry.pid,
            has_motors: !is_no_rumble(entry.vid, entry.pid),
            conv: opts.conv,
        };
        match setup_pad(port.as_mut(), clock, &input) {
            Ok((setup, info)) => {
                return Ok(OpenedPad {
                    port,
                    setup,
                    info,
                    name: entry.name(),
                    entry: (*entry).clone(),
                });
            }
            Err(e) => last_error = e.0, // the device is dropped (closed) here
        }
    }
    Err(PadOpenError::CannotOpen {
        candidates: candidates.len(),
        last_error,
    })
}

// ------------------------------------------------------------------ hidapi

/// The real HID backend. Owned by the supervisor (a `HidApi` re-enumerates through `&mut self`).
pub struct HidapiBackend {
    api: HidApi,
}

impl HidapiBackend {
    pub fn new() -> Result<Self, String> {
        HidApi::new()
            .map(|api| HidapiBackend { api })
            .map_err(|e| e.to_string())
    }
}

impl HidBackend for HidapiBackend {
    fn enumerate(&mut self) -> Result<Vec<HidEntry>, String> {
        self.api.refresh_devices().map_err(|e| e.to_string())?;
        Ok(self
            .api
            .device_list()
            .map(|d| HidEntry {
                path: d.path().to_string_lossy().into_owned(),
                vid: d.vendor_id(),
                pid: d.product_id(),
                product: d.product_string().map(str::to_owned),
                manufacturer: d.manufacturer_string().map(str::to_owned),
                usage_page: d.usage_page(),
                usage: d.usage(),
                bus: d.bus_type().into(),
            })
            .collect())
    }

    fn open(&mut self, entry: &HidEntry) -> Result<Box<dyn HidPort>, PadLost> {
        let path =
            CString::new(entry.path.as_str()).map_err(|e| PadLost(format!("bad HID path: {e}")))?;
        let dev = self
            .api
            .open_path(&path)
            .map_err(|e| PadLost(format!("cannot open {}: {e}", entry.path)))?;
        Ok(Box::new(HidapiPort(dev)))
    }
}

/// An opened hidapi device as a [`HidPort`]. Blocking mode (hidapi's default) stays on: the pump only
/// calls [`HidPort::read`] with a timeout above 0, which wakes as soon as a report arrives.
pub struct HidapiPort(HidDevice);

impl HidPort for HidapiPort {
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, PadLost> {
        // Timeout 0 would poll and -1 would block forever: neither is ever wanted.
        self.0
            .read_timeout(buf, timeout_ms.max(1))
            .map_err(|e| PadLost(format!("controller read failed: {e}")))
    }

    fn write(&mut self, report: &[u8]) -> Result<usize, PadLost> {
        self.0
            .write(report)
            .map_err(|e| PadLost(format!("controller write failed: {e}")))
    }

    fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, PadLost> {
        self.0
            .get_feature_report(buf)
            .map_err(|e| PadLost(format!("feature report failed: {e}")))
    }

    /// `hid_read_timeout(.., 0)`: returns at once, with a report when one is queued. Unlike hidapi's
    /// `set_blocking_mode(false)` this leaves the device in blocking mode.
    fn read_queued(&mut self, buf: &mut [u8]) -> Result<usize, PadLost> {
        self.0
            .read_timeout(buf, 0)
            .map_err(|e| PadLost(format!("controller read failed: {e}")))
    }
}
