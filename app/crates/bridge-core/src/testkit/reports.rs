//! Builders for synthetic HID reports used by the tests. Struct update
//! syntax sets the fields a test cares about:
//! `DsReport { lx: 0, b0: 0x28, ..Default::default() }.build()`.

use crate::parse::TouchPoint;

/// Two finger-up points (the default of the builders).
pub const NO_TOUCH: [TouchPoint; 2] = [TouchPoint {
    active: false,
    id: 0,
    x: 0,
    y: 0,
}; 2];

/// A DualSense input report (USB 0x01, 64 bytes; Bluetooth 0x31, 78 bytes).
#[derive(Debug, Clone)]
pub struct DsReport {
    pub lx: u8,
    pub ly: u8,
    pub rx: u8,
    pub ry: u8,
    pub l2: u8,
    pub r2: u8,
    pub b0: u8,
    pub b1: u8,
    pub b2: u8,
    pub gyro: [i16; 3],
    pub accel: [i16; 3],
    pub bt: bool,
    /// Sensor timestamp, 1/3 us ticks.
    pub ts: u32,
    /// The two touch points.
    pub touch: [TouchPoint; 2],
    /// Write the touch block one byte early (common +31, the SCUF in PS mode) instead of +32.
    pub touch_early: bool,
}

impl Default for DsReport {
    fn default() -> Self {
        DsReport {
            lx: 128,
            ly: 128,
            rx: 128,
            ry: 128,
            l2: 0,
            r2: 0,
            b0: 0x08,
            b1: 0,
            b2: 0,
            gyro: [0; 3],
            accel: [0; 3],
            bt: false,
            ts: 0,
            touch: NO_TOUCH,
            touch_early: false,
        }
    }
}

fn put_touch(r: &mut [u8], at: usize, points: [TouchPoint; 2]) {
    for (i, p) in points.iter().enumerate() {
        r[at + 4 * i..at + 4 * i + 4].copy_from_slice(&p.to_bytes());
    }
}

fn put_i16s(r: &mut [u8], at: usize, v: [i16; 3]) {
    for (i, x) in v.iter().enumerate() {
        r[at + 2 * i..at + 2 * i + 2].copy_from_slice(&x.to_le_bytes());
    }
}

impl DsReport {
    pub fn build(&self) -> Vec<u8> {
        let base = if self.bt { 2 } else { 1 };
        let mut r = vec![0u8; if self.bt { 78 } else { 64 }];
        r[0] = if self.bt { 0x31 } else { 0x01 };
        r[base..base + 6].copy_from_slice(&[self.lx, self.ly, self.rx, self.ry, self.l2, self.r2]);
        r[base + 7..base + 10].copy_from_slice(&[self.b0, self.b1, self.b2]);
        put_i16s(&mut r, base + 15, self.gyro);
        put_i16s(&mut r, base + 21, self.accel);
        r[base + 27..base + 31].copy_from_slice(&self.ts.to_le_bytes());
        put_touch(
            &mut r,
            base + if self.touch_early { 31 } else { 32 },
            self.touch,
        );
        r
    }
}

/// A DualShock 4 input report (USB 0x01, 64 bytes; Bluetooth 0x11, 78 bytes).
#[derive(Debug, Clone)]
pub struct Ds4Report {
    pub lx: u8,
    pub ly: u8,
    pub rx: u8,
    pub ry: u8,
    pub l2: u8,
    pub r2: u8,
    pub b0: u8,
    pub b1: u8,
    pub b2: u8,
    pub gyro: [i16; 3],
    pub accel: [i16; 3],
    pub bt: bool,
    /// Sensor timestamp, 16/3 us ticks (low 16 bits used).
    pub ts: u32,
    /// The touch reports in order, oldest first (each holds two points). The report count byte is
    /// their number unless `touch_num` says otherwise; only as many as fit are written (3 USB, 4 BT).
    pub touch: Vec<[TouchPoint; 2]>,
    /// The touch report count byte as the pad would send it (`None` = `touch.len()`).
    pub touch_num: Option<u8>,
}

impl Default for Ds4Report {
    fn default() -> Self {
        let d = DsReport::default();
        Ds4Report {
            lx: d.lx,
            ly: d.ly,
            rx: d.rx,
            ry: d.ry,
            l2: d.l2,
            r2: d.r2,
            b0: d.b0,
            b1: d.b1,
            b2: d.b2,
            gyro: d.gyro,
            accel: d.accel,
            bt: d.bt,
            ts: d.ts,
            touch: Vec::new(),
            touch_num: None,
        }
    }
}

impl Ds4Report {
    pub fn build(&self) -> Vec<u8> {
        let base = if self.bt { 3 } else { 1 };
        let mut r = vec![0u8; if self.bt { 78 } else { 64 }];
        r[0] = if self.bt { 0x11 } else { 0x01 };
        r[base..base + 4].copy_from_slice(&[self.lx, self.ly, self.rx, self.ry]);
        r[base + 4..base + 7].copy_from_slice(&[self.b0, self.b1, self.b2]);
        r[base + 7] = self.l2;
        r[base + 8] = self.r2;
        r[base + 9..base + 11].copy_from_slice(&(self.ts as u16).to_le_bytes());
        put_i16s(&mut r, base + 12, self.gyro);
        put_i16s(&mut r, base + 18, self.accel);
        r[base + 32] = self.touch_num.unwrap_or(self.touch.len() as u8);
        let room = if self.bt { 4 } else { 3 };
        for (k, pair) in self.touch.iter().take(room).enumerate() {
            let at = base + 33 + 9 * k;
            r[at] = k as u8; // the touch report's own time stamp
            put_touch(&mut r, at + 1, *pair);
        }
        r
    }
}

/// A calibration feature report (DualSense 0x05, DS4 0x02 USB / 0x05 BT). The default is the flat
/// calibration of the Python tests: plus/minus = +-8192, bias 0, 1 G = 8192 LSB, gyro 1080/16384 dps
/// per LSB.
#[derive(Debug, Clone)]
pub struct CalReport {
    pub report_id: u8,
    pub length: usize,
    pub gyro_bias: [i16; 3],
    pub gyro_plus: [i16; 3],
    pub gyro_minus: [i16; 3],
    pub speed: [i16; 2],
    pub accel: [[i16; 2]; 3],
    pub ds4_bluetooth: bool,
}

impl Default for CalReport {
    fn default() -> Self {
        CalReport {
            report_id: 0x05,
            length: 41,
            gyro_bias: [0; 3],
            gyro_plus: [8192; 3],
            gyro_minus: [-8192; 3],
            speed: [540, 540],
            accel: [[8192, -8192]; 3],
            ds4_bluetooth: false,
        }
    }
}

impl CalReport {
    pub fn build(&self) -> Vec<u8> {
        let mut r = vec![0u8; self.length];
        r[0] = self.report_id;
        put_i16s(&mut r, 1, self.gyro_bias);
        if self.ds4_bluetooth {
            put_i16s(&mut r, 7, self.gyro_plus);
            put_i16s(&mut r, 13, self.gyro_minus);
        } else {
            for i in 0..3 {
                let at = 7 + 4 * i;
                r[at..at + 2].copy_from_slice(&self.gyro_plus[i].to_le_bytes());
                r[at + 2..at + 4].copy_from_slice(&self.gyro_minus[i].to_le_bytes());
            }
        }
        r[19..21].copy_from_slice(&self.speed[0].to_le_bytes());
        r[21..23].copy_from_slice(&self.speed[1].to_le_bytes());
        for (i, a) in self.accel.iter().enumerate() {
            let at = 23 + 4 * i;
            r[at..at + 2].copy_from_slice(&a[0].to_le_bytes());
            r[at + 2..at + 4].copy_from_slice(&a[1].to_le_bytes());
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_have_the_python_layout() {
        let r = DsReport {
            lx: 1,
            b1: 7,
            gyro: [1, -2, 3],
            ts: 0x0102_0304,
            ..Default::default()
        }
        .build();
        assert_eq!((r.len(), r[0], r[1], r[8]), (64, 0x01, 1, 0x08));
        assert_eq!(r[9], 7);
        assert_eq!(r[16..22], [1, 0, 0xFE, 0xFF, 3, 0]);
        assert_eq!(r[28..32], [4, 3, 2, 1]);
        let bt = DsReport {
            bt: true,
            ..Default::default()
        }
        .build();
        assert_eq!((bt.len(), bt[0]), (78, 0x31));
        let d4 = Ds4Report {
            l2: 9,
            r2: 8,
            ts: 0xBEEF,
            bt: true,
            ..Default::default()
        }
        .build();
        assert_eq!((d4.len(), d4[0], d4[10], d4[11]), (78, 0x11, 9, 8));
        assert_eq!(d4[12..14], [0xEF, 0xBE]);
        let cal = CalReport::default().build();
        assert_eq!((cal.len(), cal[0]), (41, 0x05));
        assert_eq!(cal[19..23], [0x1C, 0x02, 0x1C, 0x02]); // speed 540, 540
    }
}
