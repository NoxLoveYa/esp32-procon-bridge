//! HID report parsers for DualSense / DualSense Edge and DualShock 4 layouts.
//!
//! Offsets follow Linux `drivers/hid/hid-playstation.c` and were cross-checked against SDL's hidapi
//! PS4/PS5 drivers. `data` is what hidapi returns: report ID first.
//!
//! DualSense common block (starts at `data[1]` on USB 0x01, `data[2]` on BT 0x31):
//!   +0 lx +1 ly +2 rx +3 ry +4 L2 +5 R2 +6 seq +7..10 buttons[4] +11..14 reserved
//!   +15..20 gyro x,y,z (s16 LE)  +21..26 accel x,y,z (s16 LE)  +27..30 sensor timestamp (u32)
//! DualShock 4 common block (starts at `data[1]` on USB 0x01, `data[3]` on BT 0x11):
//!   +0 lx +1 ly +2 rx +3 ry +4..6 buttons[3] +7 L2 +8 R2 +9..10 timestamp +11 temp
//!   +12..17 gyro x,y,z  +18..23 accel x,y,z
//! buttons[0]: low nibble hat (0=N .. 7=NW, 8=neutral), Square 0x10, Cross 0x20, Circle 0x40, Triangle 0x80
//! buttons[1]: L1 0x01 R1 0x02 L2 0x04 R2 0x08 Create/Share 0x10 Options 0x20 L3 0x40 R3 0x80
//! buttons[2]: PS 0x01 Touchpad 0x02 (Mute 0x04 on DualSense)

use serde::{Deserialize, Serialize};

/// Report layout of a pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    DualSense,
    Ds4,
}

impl Format {
    /// Name used in settings, logs and the UI (`dualsense`, `ds4`).
    pub const fn name(self) -> &'static str {
        match self {
            Format::DualSense => "dualsense",
            Format::Ds4 => "ds4",
        }
    }

    /// Inverse of [`Format::name`].
    pub fn from_name(name: &str) -> Option<Format> {
        match name {
            "dualsense" => Some(Format::DualSense),
            "ds4" => Some(Format::Ds4),
            _ => None,
        }
    }
}

impl std::fmt::Display for Format {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

pub const FORMATS: [Format; 2] = [Format::DualSense, Format::Ds4];

/// VID:PID -> report layout.
pub const KNOWN_DEVICES: &[((u16, u16), Format)] = &[
    ((0x054C, 0x0CE6), Format::DualSense), // DualSense
    ((0x054C, 0x0DF2), Format::DualSense), // DualSense Edge
    ((0x054C, 0x05C4), Format::Ds4),       // DualShock 4 v1
    ((0x054C, 0x09CC), Format::Ds4),       // DualShock 4 v2
    ((0x054C, 0x0BA0), Format::Ds4),       // DualShock 4 USB wireless adapter
    ((0x1B1C, 0x3A29), Format::DualSense), // Scuf Omega wireless receiver, PS5 mode (USB, 64 B report 0x01, 251 Hz)
];

/// The Scuf Omega receiver in PC mode: not opened, it only produces a hint (design section 7.4).
pub const SCUF_PC_MODE: (u16, u16) = (0x1B1C, 0x3A2A);

/// Devices that have no rumble motors: no output report is ever written to them. The Scuf Omega has
/// none, and in PS5 mode it takes no DualSense output reports.
pub const NO_RUMBLE: &[(u16, u16)] = &[(0x1B1C, 0x3A29)];

/// Layout of a known VID:PID.
pub fn known_format(vid: u16, pid: u16) -> Option<Format> {
    KNOWN_DEVICES
        .iter()
        .find(|(id, _)| *id == (vid, pid))
        .map(|(_, f)| *f)
}

/// Where a pad puts its touch data inside the input report (design section 6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TouchLayout {
    /// DualSense / Edge: two 4-byte points at common block +32.
    DualSense,
    /// SCUF in PS mode: the same two points one byte early, at common block +31.
    DualSenseEarly,
    /// DualShock 4: a count at common +32, then 9-byte touch reports (timestamp, two points).
    Ds4,
    /// The device has no touch data (or it is not known): `touch_valid` stays false.
    None,
}

impl TouchLayout {
    /// The layout of an unknown device that is parsed as `fmt`.
    pub const fn standard(fmt: Format) -> TouchLayout {
        match fmt {
            Format::DualSense => TouchLayout::DualSense,
            Format::Ds4 => TouchLayout::Ds4,
        }
    }
}

/// Per-device touch quirks: the pads whose touch block is not where the standard layout of their
/// [`Format`] puts it. `verified` = seen on the real device. Every VID:PID here is also in
/// [`KNOWN_DEVICES`] (a test checks it).
pub const TOUCH_QUIRKS: &[((u16, u16), TouchLayout, bool)] = &[
    // Scuf Omega receiver, PS5 mode. Third-party analysis of the PID 3A27 PS mode puts the touch block
    // one byte early. Verified on the real receiver (design H21, WP15, 2026-12-01): 75 s of one finger,
    // two fingers and clicks; at report byte 32 (common +31) all 8044 active points are in range
    // (x 0..1919, y 0..1079), at the standard byte 33 15509 of 20287 are not.
    ((0x1B1C, 0x3A29), TouchLayout::DualSenseEarly, true),
];

/// What the app knows about one device: how to parse it and where its touch block is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceInfo {
    pub format: Format,
    pub touch: TouchLayout,
    /// The touch layout was confirmed on the real device (the Linux driver's layouts count as confirmed).
    pub touch_verified: bool,
}

/// Format and touch layout of a known VID:PID.
pub fn device_info(vid: u16, pid: u16) -> Option<DeviceInfo> {
    let format = known_format(vid, pid)?;
    Some(
        match TOUCH_QUIRKS.iter().find(|(id, _, _)| *id == (vid, pid)) {
            Some((_, touch, verified)) => DeviceInfo {
                format,
                touch: *touch,
                touch_verified: *verified,
            },
            None => DeviceInfo {
                format,
                touch: TouchLayout::standard(format),
                touch_verified: true,
            },
        },
    )
}

/// The touch layout to parse a pad with: its quirk, else the standard layout of `fmt` (an unknown device
/// forced to a format).
pub fn touch_layout_for(vid: u16, pid: u16, fmt: Format) -> TouchLayout {
    device_info(vid, pid)
        .filter(|d| d.format == fmt)
        .map_or(TouchLayout::standard(fmt), |d| d.touch)
}

/// The device has no rumble motors.
pub fn is_no_rumble(vid: u16, pid: u16) -> bool {
    NO_RUMBLE.contains(&(vid, pid))
}

pub const DS_USB_ID: u8 = 0x01;
pub const DS_BT_ID: u8 = 0x31;
pub const DS4_USB_ID: u8 = 0x01;
pub const DS4_BT_ID: u8 = 0x11;

/// Feature report IDs for factory IMU calibration.
pub const DS_CALIB_ID: u8 = 0x05;
pub const DS_CALIB_LEN: usize = 41;
pub const DS4_CALIB_USB_ID: u8 = 0x02;
pub const DS4_CALIB_USB_LEN: usize = 37;
pub const DS4_CALIB_BT_ID: u8 = 0x05;
pub const DS4_CALIB_BT_LEN: usize = 41;

/// Sensor timestamps (hid-playstation.c): DualSense u32 at common +27 in 1/3 us ticks; DualShock 4
/// u16 at common +9 in 16/3 us ticks. Wrap = modulus of the counter.
pub const DS_TS_UNIT: f64 = 1e-6 / 3.0;
pub const DS_TS_WRAP: u64 = 1 << 32;
pub const DS4_TS_UNIT: f64 = 16e-6 / 3.0;
pub const DS4_TS_WRAP: u64 = 1 << 16;

/// Touchpad width and height in pad units (DualSense 1920 x 1080, DualShock 4 1920 x 942).
pub const TOUCH_WIDTH: u16 = 1920;
pub const DS_TOUCH_HEIGHT: u16 = 1080;
pub const DS4_TOUCH_HEIGHT: u16 = 942;

/// One finger on the touchpad. Inactive points keep stale coordinates; `id` counts touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TouchPoint {
    pub active: bool,
    /// 7-bit touch id: a new touch gets a new id.
    pub id: u8,
    /// 0..4095 on the wire, 0..1919 on the pad.
    pub x: u16,
    pub y: u16,
}

impl TouchPoint {
    /// Decode the 4 bytes `contact, x_lo, x_hi:4|y_lo:4, y_hi` (`DS_TOUCH_POINT_*` in hid-playstation.c).
    pub fn from_bytes(b: [u8; 4]) -> TouchPoint {
        TouchPoint {
            active: b[0] & 0x80 == 0,
            id: b[0] & 0x7F,
            x: u16::from(b[1]) | u16::from(b[2] & 0x0F) << 8,
            y: u16::from(b[2] >> 4) | u16::from(b[3]) << 4,
        }
    }

    /// Inverse of [`TouchPoint::from_bytes`] (x and y are cut to 12 bits).
    pub fn to_bytes(self) -> [u8; 4] {
        let (x, y) = (self.x & 0x0FFF, self.y & 0x0FFF);
        [
            (self.id & 0x7F) | if self.active { 0 } else { 0x80 },
            x as u8,
            (x >> 8) as u8 | ((y & 0x0F) as u8) << 4,
            (y >> 4) as u8,
        ]
    }
}

/// One parsed pad report. `Copy`: it travels through the live-state triple buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PadState {
    pub lx: u8,
    pub ly: u8,
    pub rx: u8,
    pub ry: u8,
    /// Analog 0..255.
    pub l2: u8,
    pub r2: u8,
    /// 0..7 clockwise from north, 8 = neutral.
    pub hat: u8,
    pub square: bool,
    pub cross: bool,
    pub circle: bool,
    pub triangle: bool,
    pub l1: bool,
    pub r1: bool,
    pub l2_digital: bool,
    pub r2_digital: bool,
    pub create: bool,
    pub options: bool,
    pub l3: bool,
    pub r3: bool,
    pub ps: bool,
    pub touchpad: bool,
    /// Raw s16, device axes.
    pub gyro: [i16; 3],
    /// Raw s16, device axes.
    pub accel: [i16; 3],
    /// The pad's own sensor timestamp: raw ticks. `None` when the report is too short to carry one.
    pub timestamp: Option<u32>,
    /// Seconds per timestamp tick (0 without a timestamp).
    pub ts_unit: f64,
    /// Wrap modulus of the timestamp counter.
    pub ts_wrap: u64,
    /// The two touch points of the report (the newest touch report on a DualShock 4).
    pub touch: [TouchPoint; 2],
    /// The report carried a touch sample. False for a short report, a DualShock 4 report with no touch
    /// report in it, or a device without touch data: the previous touch output is held.
    pub touch_valid: bool,
}

impl Default for PadState {
    fn default() -> Self {
        PadState {
            lx: 128,
            ly: 128,
            rx: 128,
            ry: 128,
            l2: 0,
            r2: 0,
            hat: 8,
            square: false,
            cross: false,
            circle: false,
            triangle: false,
            l1: false,
            r1: false,
            l2_digital: false,
            r2_digital: false,
            create: false,
            options: false,
            l3: false,
            r3: false,
            ps: false,
            touchpad: false,
            gyro: [0; 3],
            accel: [0; 3],
            timestamp: None,
            ts_unit: 0.0,
            ts_wrap: 0,
            touch: [TouchPoint::default(); 2],
            touch_valid: false,
        }
    }
}

/// Names of the 14 two-state buttons, bit `i` of [`PadState::buttons_mask`] (declaration order of the
/// Python `PadState`, the order of `ps.buttons` in the UI payload).
pub const BUTTON_NAMES: [&str; 14] = [
    "square", "cross", "circle", "triangle", "l1", "r1", "l2", "r2", "create", "options", "l3",
    "r3", "ps", "touchpad",
];

impl PadState {
    /// The 14 two-state buttons as a bitmask: square 0, cross 1, circle 2, triangle 3, l1 4, r1 5,
    /// l2 (digital click) 6, r2 (digital click) 7, create 8, options 9, l3 10, r3 11, ps 12, touchpad 13.
    /// The d-pad is `hat`, the analog triggers are `l2` / `r2`.
    pub fn buttons_mask(&self) -> u32 {
        let flags = [
            self.square,
            self.cross,
            self.circle,
            self.triangle,
            self.l1,
            self.r1,
            self.l2_digital,
            self.r2_digital,
            self.create,
            self.options,
            self.l3,
            self.r3,
            self.ps,
            self.touchpad,
        ];
        flags
            .iter()
            .enumerate()
            .fold(0, |m, (i, on)| m | (u32::from(*on) << i))
    }

    /// Inverse of [`PadState::buttons_mask`] (analog triggers, sticks and IMU untouched).
    pub fn set_buttons_mask(&mut self, mask: u32) {
        let bit = |i: u32| mask >> i & 1 != 0;
        self.square = bit(0);
        self.cross = bit(1);
        self.circle = bit(2);
        self.triangle = bit(3);
        self.l1 = bit(4);
        self.r1 = bit(5);
        self.l2_digital = bit(6);
        self.r2_digital = bit(7);
        self.create = bit(8);
        self.options = bit(9);
        self.l3 = bit(10);
        self.r3 = bit(11);
        self.ps = bit(12);
        self.touchpad = bit(13);
    }

    /// Pressed buttons as names, like Python `button_names()` (for the raw dump, not the hot path).
    pub fn button_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        let plain = [
            ("square", self.square),
            ("cross", self.cross),
            ("circle", self.circle),
            ("triangle", self.triangle),
            ("l1", self.l1),
            ("r1", self.r1),
            ("create", self.create),
            ("options", self.options),
            ("l3", self.l3),
            ("r3", self.r3),
            ("ps", self.ps),
            ("touchpad", self.touchpad),
        ];
        names.extend(
            plain
                .iter()
                .filter(|(_, on)| *on)
                .map(|(n, _)| (*n).to_owned()),
        );
        if self.l2_digital || self.l2 != 0 {
            names.push("l2".to_owned());
        }
        if self.r2_digital || self.r2 != 0 {
            names.push("r2".to_owned());
        }
        if self.hat < 8 {
            names.push(format!("hat{}", self.hat));
        }
        names
    }
}

struct Common {
    sticks: [u8; 4],
    l2: u8,
    r2: u8,
    b0: u8,
    b1: u8,
    b2: u8,
    gyro: [i16; 3],
    accel: [i16; 3],
    timestamp: Option<u32>,
    ts_unit: f64,
    ts_wrap: u64,
}

fn state(c: Common) -> PadState {
    let (b0, b1, b2) = (c.b0, c.b1, c.b2);
    PadState {
        lx: c.sticks[0],
        ly: c.sticks[1],
        rx: c.sticks[2],
        ry: c.sticks[3],
        l2: c.l2,
        r2: c.r2,
        hat: if b0 & 0x0F < 8 { b0 & 0x0F } else { 8 },
        square: b0 & 0x10 != 0,
        cross: b0 & 0x20 != 0,
        circle: b0 & 0x40 != 0,
        triangle: b0 & 0x80 != 0,
        l1: b1 & 0x01 != 0,
        r1: b1 & 0x02 != 0,
        l2_digital: b1 & 0x04 != 0,
        r2_digital: b1 & 0x08 != 0,
        create: b1 & 0x10 != 0,
        options: b1 & 0x20 != 0,
        l3: b1 & 0x40 != 0,
        r3: b1 & 0x80 != 0,
        ps: b2 & 0x01 != 0,
        touchpad: b2 & 0x02 != 0,
        gyro: c.gyro,
        accel: c.accel,
        timestamp: c.timestamp,
        ts_unit: c.ts_unit,
        ts_wrap: c.ts_wrap,
        touch: [TouchPoint::default(); 2],
        touch_valid: false,
    }
}

/// The two points at `data[at..at + 8]`, `None` when the report is too short.
fn touch_pair(data: &[u8], at: usize) -> Option<[TouchPoint; 2]> {
    let b = data.get(at..at + 8)?;
    Some([
        TouchPoint::from_bytes([b[0], b[1], b[2], b[3]]),
        TouchPoint::from_bytes([b[4], b[5], b[6], b[7]]),
    ])
}

fn with_touch(mut st: PadState, pair: Option<[TouchPoint; 2]>) -> PadState {
    if let Some(p) = pair {
        st.touch = p;
        st.touch_valid = true;
    }
    st
}

fn i16s(data: &[u8], at: usize) -> [i16; 3] {
    let v = |i: usize| i16::from_le_bytes([data[at + 2 * i], data[at + 2 * i + 1]]);
    [v(0), v(1), v(2)]
}

/// A DualSense report (USB 0x01, Bluetooth 0x31). `None` for another ID or a short report. Touch is
/// read with the standard DualSense layout.
pub fn parse_dualsense(data: &[u8]) -> Option<PadState> {
    parse_dualsense_with(data, TouchLayout::DualSense)
}

/// [`parse_dualsense`] with the touch layout of the device (`DualSenseEarly` puts the points at common
/// +31, `None` and any DualShock 4 layout leave `touch_valid` false).
pub fn parse_dualsense_with(data: &[u8], touch: TouchLayout) -> Option<PadState> {
    let base = match *data.first()? {
        DS_USB_ID => 1,
        DS_BT_ID => 2,
        _ => return None,
    };
    if data.len() < base + 27 {
        return None;
    }
    let timestamp = (data.len() >= base + 31).then(|| {
        let i = base + 27;
        u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]])
    });
    let pair = match touch {
        TouchLayout::DualSense => touch_pair(data, base + 32),
        TouchLayout::DualSenseEarly => touch_pair(data, base + 31),
        TouchLayout::Ds4 | TouchLayout::None => None,
    };
    Some(with_touch(
        state(Common {
            sticks: [data[base], data[base + 1], data[base + 2], data[base + 3]],
            l2: data[base + 4],
            r2: data[base + 5],
            b0: data[base + 7],
            b1: data[base + 8],
            b2: data[base + 9],
            gyro: i16s(data, base + 15),
            accel: i16s(data, base + 21),
            timestamp,
            ts_unit: DS_TS_UNIT,
            ts_wrap: DS_TS_WRAP,
        }),
        pair,
    ))
}

/// A DualShock 4 report (USB 0x01, Bluetooth 0x11). `None` for another ID or a short report (this
/// includes the 10-byte BT "minimal" 0x01 report). Touch is read with the DualShock 4 layout.
pub fn parse_ds4(data: &[u8]) -> Option<PadState> {
    parse_ds4_with(data, TouchLayout::Ds4)
}

/// [`parse_ds4`] with the touch layout of the device (anything but `Ds4` leaves `touch_valid` false).
pub fn parse_ds4_with(data: &[u8], touch: TouchLayout) -> Option<PadState> {
    let base = match *data.first()? {
        DS4_USB_ID => 1,
        DS4_BT_ID => 3,
        _ => return None,
    };
    if data.len() < base + 24 {
        return None;
    }
    let ts = u16::from_le_bytes([data[base + 9], data[base + 10]]);
    let pair = match touch {
        TouchLayout::Ds4 => ds4_touch(data, base),
        _ => None,
    };
    Some(with_touch(
        state(Common {
            sticks: [data[base], data[base + 1], data[base + 2], data[base + 3]],
            l2: data[base + 7],
            r2: data[base + 8],
            b0: data[base + 4],
            b1: data[base + 5],
            b2: data[base + 6],
            gyro: i16s(data, base + 12),
            accel: i16s(data, base + 18),
            timestamp: Some(u32::from(ts)),
            ts_unit: DS4_TS_UNIT,
            ts_wrap: DS4_TS_WRAP,
        }),
        pair,
    ))
}

/// The newest DualShock 4 touch report: `data[base + 32]` counts them (at most 3 on USB, 4 on Bluetooth,
/// and only those that fit in the report), report k starts at `base + 33 + 9k` with a timestamp byte and
/// two points. `None` when the count is 0 or the report holds none.
fn ds4_touch(data: &[u8], base: usize) -> Option<[TouchPoint; 2]> {
    let max = if base == 1 { 3 } else { 4 };
    let n = usize::from(*data.get(base + 32)?).min(max);
    let n = (0..=n)
        .rev()
        .find(|k| base + 33 + 9 * k <= data.len())
        .unwrap_or(0);
    let k = n.checked_sub(1)?;
    touch_pair(data, base + 33 + 9 * k + 1)
}

/// Parse with the layout's parser and its standard touch layout.
pub fn parse_report(fmt: Format, data: &[u8]) -> Option<PadState> {
    parse_report_with(fmt, TouchLayout::standard(fmt), data)
}

/// Parse with the layout's parser and the device's touch layout (see [`touch_layout_for`]).
pub fn parse_report_with(fmt: Format, touch: TouchLayout, data: &[u8]) -> Option<PadState> {
    match fmt {
        Format::DualSense => parse_dualsense_with(data, touch),
        Format::Ds4 => parse_ds4_with(data, touch),
    }
}

/// The report carries the Bluetooth ID of the layout.
pub fn is_bluetooth_report(fmt: Format, data: &[u8]) -> bool {
    let id = match fmt {
        Format::DualSense => DS_BT_ID,
        Format::Ds4 => DS4_BT_ID,
    };
    data.first() == Some(&id)
}

/// Best guess of the layout from one report; `None` when it cannot tell.
///
/// Both layouts use report 0x01 with 64 bytes over USB, so the hat position tells them apart: at rest
/// the hat nibble is 8, at `data[8]` on DualSense and at `data[5]` on DS4 (where the other byte is a
/// trigger, normally 0).
pub fn guess_format(data: &[u8]) -> Option<Format> {
    let id = *data.first()?;
    if id == DS_BT_ID {
        return Some(Format::DualSense);
    }
    if id == DS4_BT_ID {
        return Some(Format::Ds4);
    }
    if id == 0x01 && data.len() >= 28 {
        let (h_ds, h_ds4) = (data[8] & 0x0F, data[5] & 0x0F);
        if h_ds == 8 && h_ds4 != 8 {
            return Some(Format::DualSense);
        }
        if h_ds4 == 8 && h_ds != 8 {
            return Some(Format::Ds4);
        }
    }
    None
}

// ---------------------------------------------------------------- calibration

/// Per-axis device calibration, axes in device order (x, y, z).
///
/// gyro: `dps = (raw - gyro_bias) * gyro_dps_per_lsb`; accel: `G = (raw - accel_bias) * accel_g_per_lsb`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImuCalibration {
    pub gyro_bias: [f64; 3],
    pub gyro_dps_per_lsb: [f64; 3],
    pub accel_bias: [f64; 3],
    pub accel_g_per_lsb: [f64; 3],
    pub from_device: bool,
}

impl Default for ImuCalibration {
    /// Nominal scales: gyro 1/16 dps per LSB, accel 1/8192 G per LSB, no bias.
    fn default() -> Self {
        ImuCalibration {
            gyro_bias: [0.0; 3],
            gyro_dps_per_lsb: [1.0 / 16.0; 3],
            accel_bias: [0.0; 3],
            accel_g_per_lsb: [1.0 / 8192.0; 3],
            from_device: false,
        }
    }
}

/// Parse DualSense feature 0x05 / DS4 feature 0x02 (USB) or 0x05 (BT).
///
/// Same math as hid-playstation.c and SDL: gyro scale = (speed+ + speed-) / (axis+ - axis-), accel
/// bias = plus - range/2, accel scale = 2 G / range. Unlike Linux (bias 0) the gyro zero bias is
/// subtracted, as SDL does. Falls back to nominal scales when the report is short or the values are
/// implausible (clone or broken device).
pub fn parse_calibration(report: &[u8], ds4_bluetooth: bool) -> ImuCalibration {
    let default = ImuCalibration::default();
    if report.len() < 35 {
        return default;
    }
    let s = |off: usize| i32::from(i16::from_le_bytes([report[off], report[off + 1]]));
    let gbias = [s(1), s(3), s(5)];
    let (plus, minus) = if ds4_bluetooth {
        ([s(7), s(9), s(11)], [s(13), s(15), s(17)])
    } else {
        ([s(7), s(11), s(15)], [s(9), s(13), s(17)])
    };
    let speed_2x = s(19) + s(21);
    let acc = [(s(23), s(25)), (s(27), s(29)), (s(31), s(33))];

    let mut gscale = [0.0f64; 3];
    let mut ascale = [0.0f64; 3];
    let mut abias = [0.0f64; 3];
    for i in 0..3 {
        let denom = plus[i] - minus[i];
        if denom == 0 || speed_2x <= 0 {
            return default;
        }
        gscale[i] = f64::from(speed_2x) / f64::from(denom);
        let rng = acc[i].0 - acc[i].1;
        if rng == 0 {
            return default;
        }
        abias[i] = f64::from(acc[i].0) - f64::from(rng) / 2.0;
        ascale[i] = 2.0 / f64::from(rng);
    }
    for i in 0..3 {
        if gbias[i].abs() > 1024 || abias[i].abs() > 1024.0 {
            return default;
        }
        if (1.0 - gscale[i] * 16.0).abs() > 0.5 || (1.0 - ascale[i] * 8192.0).abs() > 0.5 {
            return default;
        }
    }
    ImuCalibration {
        gyro_bias: gbias.map(f64::from),
        gyro_dps_per_lsb: gscale,
        accel_bias: abias,
        accel_g_per_lsb: ascale,
        from_device: true,
    }
}

// ------------------------------------------------------------- output reports

/// Length of the DualSense USB output report 0x02.
pub const DS_RUMBLE_LEN: usize = 63;
/// Length of the DualShock 4 USB output report 0x05.
pub const DS4_RUMBLE_LEN: usize = 32;

/// USB output report that only drives the rumble motors; returns its length (63 or 32). `out` is
/// zeroed first.
///
/// `left` = large (low frequency) motor, `right` = small (high frequency) motor, 0..255. DualSense:
/// report 0x02, 63 bytes. valid_flag0 = compatible vibration (0x01) + haptics select (0x02),
/// valid_flag2 = compatible vibration 2 (0x04) for newer firmware (same flags SDL sets). DualShock 4:
/// report 0x05, 32 bytes, valid_flag0 = motor (0x01).
pub fn build_rumble_report(
    fmt: Format,
    left: u8,
    right: u8,
    out: &mut [u8; DS_RUMBLE_LEN],
) -> usize {
    out.fill(0);
    match fmt {
        Format::DualSense => {
            out[0] = 0x02;
            out[1] = 0x03;
            out[3] = right;
            out[4] = left;
            out[39] = 0x04;
            DS_RUMBLE_LEN
        }
        Format::Ds4 => {
            out[0] = 0x05;
            out[1] = 0x01;
            out[4] = right;
            out[5] = left;
            DS4_RUMBLE_LEN
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::reports::{CalReport, Ds4Report, DsReport};

    #[test]
    fn parse_values_and_bluetooth_offsets() {
        for bt in [false, true] {
            let r = DsReport {
                lx: 10,
                ly: 20,
                rx: 30,
                ry: 40,
                l2: 50,
                r2: 60,
                gyro: [1, -2, 3],
                accel: [-4, 5, -6],
                bt,
                ..Default::default()
            }
            .build();
            let st = parse_dualsense(&r).unwrap();
            assert_eq!(
                (st.lx, st.ly, st.rx, st.ry, st.l2, st.r2),
                (10, 20, 30, 40, 50, 60)
            );
            assert_eq!((st.gyro, st.accel), ([1, -2, 3], [-4, 5, -6]));
            let r = Ds4Report {
                lx: 10,
                ly: 20,
                rx: 30,
                ry: 40,
                l2: 50,
                r2: 60,
                gyro: [1, -2, 3],
                accel: [-4, 5, -6],
                bt,
                ..Default::default()
            }
            .build();
            let st = parse_ds4(&r).unwrap();
            assert_eq!(
                (st.lx, st.ly, st.rx, st.ry, st.l2, st.r2),
                (10, 20, 30, 40, 50, 60)
            );
            assert_eq!((st.gyro, st.accel), ([1, -2, 3], [-4, 5, -6]));
        }
    }

    #[test]
    fn parse_sensor_timestamp() {
        let st = parse_dualsense(
            &DsReport {
                ts: 0x0102_0304,
                ..Default::default()
            }
            .build(),
        )
        .unwrap();
        assert_eq!(st.timestamp, Some(0x0102_0304));
        assert_eq!(st.ts_unit, 1e-6 / 3.0);
        assert_eq!(st.ts_wrap, 1 << 32);
        for bt in [false, true] {
            let st = parse_ds4(
                &Ds4Report {
                    ts: 0xBEEF,
                    bt,
                    ..Default::default()
                }
                .build(),
            )
            .unwrap();
            assert_eq!(st.timestamp, Some(0xBEEF));
            assert_eq!(st.ts_unit, 16e-6 / 3.0);
            assert_eq!(st.ts_wrap, 1 << 16);
        }
        // a DualSense report too short to hold the timestamp still parses, without one
        let short = DsReport::default().build();
        assert_eq!(parse_dualsense(&short[..28]).unwrap().timestamp, None);
    }

    #[test]
    fn parse_rejects_wrong_or_short_reports() {
        assert!(parse_dualsense(&[]).is_none());
        assert!(parse_dualsense(&[0; 10]).is_none());
        assert!(parse_dualsense(&[0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_none());
        assert!(parse_ds4(&[0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_none()); // BT "minimal" 10-byte report
        assert!(parse_dualsense(
            &Ds4Report {
                bt: true,
                ..Default::default()
            }
            .build()
        )
        .is_none()); // id 0x11
        assert!(parse_ds4(
            &DsReport {
                bt: true,
                ..Default::default()
            }
            .build()
        )
        .is_none()); // id 0x31
    }

    #[test]
    fn guess_format_from_one_report() {
        let ds = |bt| {
            DsReport {
                bt,
                ..Default::default()
            }
            .build()
        };
        let d4 = |bt| {
            Ds4Report {
                bt,
                ..Default::default()
            }
            .build()
        };
        assert_eq!(guess_format(&ds(false)), Some(Format::DualSense));
        assert_eq!(guess_format(&d4(false)), Some(Format::Ds4));
        assert_eq!(guess_format(&ds(true)), Some(Format::DualSense));
        assert_eq!(guess_format(&d4(true)), Some(Format::Ds4));
        assert_eq!(guess_format(&[]), None);
        assert_eq!(guess_format(&[0x01; 10]), None);
    }

    #[test]
    fn bluetooth_reports_are_recognised_by_their_id() {
        let bt = DsReport {
            bt: true,
            ..Default::default()
        }
        .build();
        assert!(is_bluetooth_report(Format::DualSense, &bt));
        assert!(!is_bluetooth_report(Format::Ds4, &bt));
        assert!(!is_bluetooth_report(
            Format::DualSense,
            &DsReport::default().build()
        ));
        assert!(!is_bluetooth_report(Format::DualSense, &[]));
    }

    #[test]
    fn output_reports() {
        let mut buf = [0u8; DS_RUMBLE_LEN];
        let n = build_rumble_report(Format::DualSense, 200, 50, &mut buf);
        assert_eq!(n, 63);
        assert!(buf[0] == 0x02 && buf[1] == 0x03 && buf[3] == 50 && buf[4] == 200);
        assert_eq!(buf[39], 0x04);
        let n = build_rumble_report(Format::Ds4, 200, 50, &mut buf);
        assert_eq!(n, 32);
        assert!(buf[0] == 0x05 && buf[1] == 0x01 && buf[4] == 50 && buf[5] == 200);
        assert!(
            buf[32..].iter().all(|b| *b == 0),
            "the buffer is cleared first"
        );
    }

    #[test]
    fn omega_is_known_as_a_dualsense_layout_device_without_rumble() {
        assert_eq!(known_format(0x1B1C, 0x3A29), Some(Format::DualSense));
        assert!(is_no_rumble(0x1B1C, 0x3A29));
        assert!(!is_no_rumble(0x054C, 0x0CE6));
        assert_eq!(known_format(SCUF_PC_MODE.0, SCUF_PC_MODE.1), None);
        assert_eq!(known_format(0x054C, 0x09CC), Some(Format::Ds4));
    }

    // --------------------------------------------------------------------------------- touch

    fn tp(active: bool, id: u8, x: u16, y: u16) -> TouchPoint {
        TouchPoint { active, id, x, y }
    }

    #[test]
    fn touch_point_bits_are_decoded_like_hid_playstation() {
        // contact: bit 7 set = no finger, low 7 bits = id; x = x_lo | (b2 & 0xF) << 8; y = b2 >> 4 | y_hi << 4
        assert_eq!(
            TouchPoint::from_bytes([0x05, 0x34, 0x52, 0x12]),
            tp(true, 5, 0x234, 0x125)
        );
        assert_eq!(
            TouchPoint::from_bytes([0x85, 0x34, 0x52, 0x12]),
            tp(false, 5, 0x234, 0x125)
        );
        assert_eq!(TouchPoint::from_bytes([0x7F, 0, 0, 0]), tp(true, 127, 0, 0));
        assert_eq!(TouchPoint::from_bytes([0x80, 0, 0, 0]), tp(false, 0, 0, 0));
        // the pad's range: x 0..1919, y 0..1079 survive the round trip, and so do the 12-bit extremes
        for (x, y) in [
            (0, 0),
            (1919, 1079),
            (1, 1),
            (960, 540),
            (4095, 4095),
            (255, 256),
        ] {
            for (active, id) in [(true, 0), (true, 127), (false, 3)] {
                let p = tp(active, id, x, y);
                assert_eq!(TouchPoint::from_bytes(p.to_bytes()), p);
            }
        }
        // 1919 = 0x77F, 1079 = 0x437
        assert_eq!(tp(true, 1, 1919, 1079).to_bytes(), [0x01, 0x7F, 0x77, 0x43]);
    }

    #[test]
    fn dualsense_touch_is_decoded_on_usb_and_bluetooth() {
        let pair = [tp(true, 9, 1919, 1079), tp(false, 4, 12, 700)];
        for bt in [false, true] {
            let st = parse_dualsense(
                &DsReport {
                    touch: pair,
                    bt,
                    ..Default::default()
                }
                .build(),
            )
            .unwrap();
            assert!(st.touch_valid, "bt={bt}");
            assert_eq!(st.touch, pair, "bt={bt}");
        }
        // USB: data[33..41], Bluetooth: data[34..42]
        let usb = DsReport {
            touch: pair,
            ..Default::default()
        }
        .build();
        assert_eq!(usb[33..37], pair[0].to_bytes());
        assert_eq!(usb[37..41], pair[1].to_bytes());
        // an idle default report: both fingers up
        let idle = parse_dualsense(&DsReport::default().build()).unwrap();
        assert!(idle.touch_valid && idle.touch.iter().all(|p| !p.active));
    }

    #[test]
    fn dualsense_early_touch_layout_reads_one_byte_before() {
        let pair = [tp(true, 2, 907, 376), tp(true, 3, 40, 41)];
        let bytes = DsReport {
            touch: pair,
            touch_early: true,
            ..Default::default()
        }
        .build();
        assert_eq!(bytes[32..36], pair[0].to_bytes());
        let early = parse_dualsense_with(&bytes, TouchLayout::DualSenseEarly).unwrap();
        assert_eq!((early.touch_valid, early.touch), (true, pair));
        // read with the standard layout it is shifted garbage, and it is not the same points
        let standard = parse_dualsense_with(&bytes, TouchLayout::DualSense).unwrap();
        assert_ne!(standard.touch, pair);
        // the other fields do not depend on the layout
        assert_eq!(
            PadState {
                touch: early.touch,
                touch_valid: true,
                ..standard
            },
            early
        );
        // no touch data: not valid, the rest parses as before
        let none = parse_dualsense_with(&bytes, TouchLayout::None).unwrap();
        assert!(!none.touch_valid);
        assert_eq!(none.touch, [TouchPoint::default(); 2]);
        assert!(
            !parse_dualsense_with(&bytes, TouchLayout::Ds4)
                .unwrap()
                .touch_valid
        );
    }

    #[test]
    fn short_reports_have_no_touch_but_still_parse() {
        let full = DsReport {
            touch: [tp(true, 1, 5, 6), tp(true, 2, 7, 8)],
            ..Default::default()
        }
        .build();
        // cut inside the second point
        for len in [28, 31, 32, 33, 40] {
            let st = parse_dualsense(&full[..len]).unwrap();
            assert!(!st.touch_valid, "len {len}");
            assert_eq!(st.touch, [TouchPoint::default(); 2]);
        }
        assert!(parse_dualsense(&full[..41]).unwrap().touch_valid);
        // early layout needs one byte less
        assert!(
            parse_dualsense_with(&full[..40], TouchLayout::DualSenseEarly)
                .unwrap()
                .touch_valid
        );
        assert!(
            !parse_dualsense_with(&full[..39], TouchLayout::DualSenseEarly)
                .unwrap()
                .touch_valid
        );
        let d4 = Ds4Report {
            touch: vec![[tp(true, 1, 5, 6), tp(true, 2, 7, 8)]],
            ..Default::default()
        }
        .build();
        for len in [25, 34, 40, 42] {
            let st = parse_ds4(&d4[..len]).unwrap();
            assert!(!st.touch_valid, "len {len}");
        }
        assert!(parse_ds4(&d4[..43]).unwrap().touch_valid);
    }

    #[test]
    fn dualshock_4_touch_uses_the_newest_of_the_reports_it_carries() {
        let report = |k: u8| {
            [
                tp(true, k, 100 * u16::from(k), 10 * u16::from(k)),
                tp(false, 0, 0, 0),
            ]
        };
        for bt in [false, true] {
            // num = 0: no touch sample
            let st = parse_ds4(
                &Ds4Report {
                    bt,
                    ..Default::default()
                }
                .build(),
            )
            .unwrap();
            assert!(!st.touch_valid, "bt={bt} num=0");
            // num = 1, 2, 3: the last one
            for n in 1..=3u8 {
                let st = parse_ds4(
                    &Ds4Report {
                        bt,
                        touch: (1..=n).map(report).collect(),
                        ..Default::default()
                    }
                    .build(),
                )
                .unwrap();
                assert!(st.touch_valid);
                assert_eq!(st.touch, report(n), "bt={bt} num={n}");
            }
            // num = 5 is clamped: 3 reports on USB, 4 on Bluetooth
            let st = parse_ds4(
                &Ds4Report {
                    bt,
                    touch: (1..=5).map(report).collect(),
                    touch_num: Some(5),
                    ..Default::default()
                }
                .build(),
            )
            .unwrap();
            assert_eq!(st.touch, report(if bt { 4 } else { 3 }), "bt={bt} num=5");
        }
        // the count byte says 4 on USB: only 3 are read
        let usb4 = Ds4Report {
            touch: (1..=3).map(report).collect(),
            touch_num: Some(4),
            ..Default::default()
        }
        .build();
        assert_eq!(parse_ds4(&usb4).unwrap().touch, report(3));
        // a count byte that promises more than the report holds: the ones that fit
        let cut = &usb4[..usb4.len() - 20];
        assert!(parse_ds4(cut).unwrap().touch_valid);
        // DualSense layouts do not read a DualShock 4 report's touch
        assert!(
            !parse_ds4_with(&usb4, TouchLayout::DualSense)
                .unwrap()
                .touch_valid
        );
    }

    #[test]
    fn touch_quirk_table_covers_the_scuf_and_stays_inside_the_known_devices() {
        for ((vid, pid), _, _) in TOUCH_QUIRKS {
            assert!(known_format(*vid, *pid).is_some(), "{vid:04x}:{pid:04x}");
        }
        let omega = device_info(0x1B1C, 0x3A29).unwrap();
        assert_eq!(omega.format, Format::DualSense);
        assert_eq!(omega.touch, TouchLayout::DualSenseEarly);
        assert!(
            omega.touch_verified,
            "seen with fingers on the real pad (H21, WP15)"
        );
        let sony = device_info(0x054C, 0x0CE6).unwrap();
        assert_eq!(
            (sony.touch, sony.touch_verified),
            (TouchLayout::DualSense, true)
        );
        assert_eq!(device_info(0x054C, 0x09CC).unwrap().touch, TouchLayout::Ds4);
        assert!(device_info(0x1234, 0x5678).is_none());
        // the layout the pump uses: a quirk for the Omega, the standard one for anything forced
        assert_eq!(
            touch_layout_for(0x1B1C, 0x3A29, Format::DualSense),
            TouchLayout::DualSenseEarly
        );
        assert_eq!(
            touch_layout_for(0x1B1C, 0x3A29, Format::Ds4),
            TouchLayout::Ds4
        );
        assert_eq!(
            touch_layout_for(0x1234, 0x5678, Format::DualSense),
            TouchLayout::DualSense
        );
        assert_eq!(
            touch_layout_for(0x1234, 0x5678, Format::Ds4),
            TouchLayout::Ds4
        );
    }

    #[test]
    fn parse_report_with_picks_the_layout_and_parse_report_the_standard_one() {
        let bytes = DsReport {
            touch: [tp(true, 6, 321, 123), TouchPoint::default()],
            touch_early: true,
            ..Default::default()
        }
        .build();
        let early =
            parse_report_with(Format::DualSense, TouchLayout::DualSenseEarly, &bytes).unwrap();
        assert_eq!(early.touch[0], tp(true, 6, 321, 123));
        assert_eq!(
            parse_report(Format::DualSense, &bytes),
            parse_report_with(Format::DualSense, TouchLayout::DualSense, &bytes)
        );
    }

    #[test]
    fn buttons_mask_follows_the_pad_state_order_and_round_trips() {
        let mut st = PadState::default();
        assert_eq!(st.buttons_mask(), 0);
        for (i, name) in BUTTON_NAMES.iter().enumerate() {
            st.set_buttons_mask(1 << i);
            assert_eq!(st.buttons_mask(), 1 << i, "{name}");
        }
        st.set_buttons_mask(0);
        st.cross = true;
        st.touchpad = true;
        assert_eq!(st.buttons_mask(), 1 << 1 | 1 << 13);
        st.set_buttons_mask(0x3FFF);
        assert!(st.square && st.touchpad && st.l2_digital && st.r3);
        // the d-pad and the analog triggers are not bits
        st.set_buttons_mask(0);
        st.hat = 3;
        st.l2 = 200;
        assert_eq!(st.buttons_mask(), 0);
    }

    #[test]
    fn button_names_list_what_is_pressed() {
        let mut st = PadState::default();
        assert!(st.button_names().is_empty());
        st.cross = true;
        st.l2 = 5;
        st.r2_digital = true;
        st.hat = 2;
        assert_eq!(st.button_names(), ["cross", "l2", "r2", "hat2"]);
    }

    #[test]
    fn nominal_calibration_defaults() {
        let c = ImuCalibration::default();
        assert!(!c.from_device);
        assert_eq!(c.gyro_dps_per_lsb, [0.0625; 3]);
        assert_eq!(c.accel_g_per_lsb, [1.0 / 8192.0; 3]);
        assert_eq!((c.gyro_bias, c.accel_bias), ([0.0; 3], [0.0; 3]));
        assert!(parse_calibration(&CalReport::default().build(), false).from_device);
    }
}
