//! HID report parsers for DualSense / DualSense Edge and DualShock 4 layouts. Port of `pc/parsers.py`.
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
    }
}

fn i16s(data: &[u8], at: usize) -> [i16; 3] {
    let v = |i: usize| i16::from_le_bytes([data[at + 2 * i], data[at + 2 * i + 1]]);
    [v(0), v(1), v(2)]
}

/// A DualSense report (USB 0x01, Bluetooth 0x31). `None` for another ID or a short report.
pub fn parse_dualsense(data: &[u8]) -> Option<PadState> {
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
    Some(state(Common {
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
    }))
}

/// A DualShock 4 report (USB 0x01, Bluetooth 0x11). `None` for another ID or a short report (this
/// includes the 10-byte BT "minimal" 0x01 report).
pub fn parse_ds4(data: &[u8]) -> Option<PadState> {
    let base = match *data.first()? {
        DS4_USB_ID => 1,
        DS4_BT_ID => 3,
        _ => return None,
    };
    if data.len() < base + 24 {
        return None;
    }
    let ts = u16::from_le_bytes([data[base + 9], data[base + 10]]);
    Some(state(Common {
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
    }))
}

/// Parse with the layout's parser.
pub fn parse_report(fmt: Format, data: &[u8]) -> Option<PadState> {
    match fmt {
        Format::DualSense => parse_dualsense(data),
        Format::Ds4 => parse_ds4(data),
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
