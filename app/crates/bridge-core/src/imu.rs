//! IMU: PlayStation device axes -> Pro Controller axes and units, the 3-sample resampler window, and
//! the drift-proof pad clock. Port of `ImuConverter`, `ImuResampler` and `ImuClock` in the Python reference's `convert.py`.
//!
//! # Axis mapping (PlayStation device axes -> Pro Controller axes)
//!
//! PlayStation frame (DualSense and DualShock 4 share it): +x = right, +y = up (out of the top face),
//! +z = toward the player (back). Gyro axes are the same x, y, z, right-hand rule. Resting flat, face
//! up: accel y = +1 G. Pro Controller frame (Linux hid-nintendo.c): +X = toward the triggers, +Y = to
//! the left, +Z = up. Resting flat: accel Z = +1 G. Inverting SDL's Switch driver conversion gives
//!
//! ```text
//! Switch X = -PS z     Switch Y = -PS x     Switch Z = +PS y
//! ```
//!
//! for accel and gyro alike (the matrix has determinant +1). Turning the pad left gives gyro Z > 0.
//!
//! Mounting tilt (PROTOCOL.md "IMU convention"): a real Pro Controller's sensor frame is rotated
//! t = 9.67 deg about Y, so lying flat it reads accel (-688, 0, 4038). After the axis swap, accel and
//! gyro are both rotated by `X' = X*cos(t) - Z*sin(t)`, `Z' = X*sin(t) + Z*cos(t)`, `Y' = Y`.
//!
//! Units: accel = G * 4096; gyro = dps * 13371 / 936 (14.2842 LSB per dps).
//!
//! # Numerics that must stay identical to Python
//!
//! The operation order of [`ImuConverter::convert`] is the one of `ImuConverter.convert`; rounding is
//! `round_ties_even`; the tilt constants come from bit patterns; the pad-clock tick difference uses
//! `rem_euclid`. Changing any of them changes INPUT bytes (the golden traces in `tests/golden/imu.json`
//! catch it).

use crate::convert::s16;
use crate::parse::{ImuCalibration, PadState};

pub const ACCEL_LSB_PER_G: f64 = 4096.0;
pub const GYRO_LSB_PER_DPS: f64 = 13371.0 / 936.0;

pub const TILT_DEG: f64 = 9.67;
/// `math.sin(math.radians(9.67))` as Python computes it, from its bit pattern so no libm difference
/// can move a payload byte. `tests` check that this platform's libm agrees.
pub const SIN_T: f64 = f64::from_bits(0x3fc5_8025_b16c_61e7);
/// `math.cos(math.radians(9.67))`.
pub const COS_T: f64 = f64::from_bits(0x3fef_8b9a_bb11_3025);

/// Lying flat on a real Pro Controller (PROTOCOL.md): accel (-688, 0, 4038), gyro 0.
pub const NEUTRAL_IMU: [i16; 6] = [-688, 0, 4038, 0, 0, 0];

/// Spacing of the 3 samples in an INPUT frame (s).
pub const IMU_PERIOD: f64 = 0.005;
/// No new pad sample for this long: the stream stalled, hold accel, gyro 0 (s).
pub const IMU_STALL: f64 = 0.02;
/// Seconds of samples kept for interpolation (the window spans 10 ms).
const HISTORY: f64 = 0.05;

/// One IMU sample: `ax, ay, az, gx, gy, gz`, Switch units and axes.
pub type Sample = [i16; 6];

/// Raw device samples -> Switch units, with the pad's own calibration folded in.
#[derive(Debug, Clone, Copy)]
pub struct ImuConverter {
    cal: ImuCalibration,
    gb: [f64; 3],
    ab: [f64; 3],
    gs: [f64; 3],
    as_: [f64; 3],
}

impl ImuConverter {
    pub fn new(cal: &ImuCalibration) -> Self {
        // Final unit scales folded into the per-axis calibration factors, so `convert` (once per pad
        // report) is straight arithmetic.
        ImuConverter {
            cal: *cal,
            gb: cal.gyro_bias,
            ab: cal.accel_bias,
            gs: cal.gyro_dps_per_lsb.map(|s| s * GYRO_LSB_PER_DPS),
            as_: cal.accel_g_per_lsb.map(|s| s * ACCEL_LSB_PER_G),
        }
    }

    pub fn calibration(&self) -> &ImuCalibration {
        &self.cal
    }

    /// Raw device samples -> `[ax, ay, az, gx, gy, gz]` in Pro Controller units and axes.
    pub fn convert(&self, gyro_raw: [i16; 3], accel_raw: [i16; 3]) -> Sample {
        let (gb, ab, gs, as_) = (&self.gb, &self.ab, &self.gs, &self.as_);
        let f = f64::from;
        // Switch (X, Y, Z) = (-z, -x, +y), then the 9.67 deg mounting tilt about Y (inlined).
        let x = -(f(accel_raw[2]) - ab[2]) * as_[2];
        let y = -(f(accel_raw[0]) - ab[0]) * as_[0];
        let z = (f(accel_raw[1]) - ab[1]) * as_[1];
        let (ax, az) = (x * COS_T - z * SIN_T, x * SIN_T + z * COS_T);
        let x = -(f(gyro_raw[2]) - gb[2]) * gs[2];
        let gy = -(f(gyro_raw[0]) - gb[0]) * gs[0];
        let z = (f(gyro_raw[1]) - gb[1]) * gs[1];
        [
            s16(ax),
            s16(y),
            s16(az),
            s16(x * COS_T - z * SIN_T),
            s16(gy),
            s16(x * SIN_T + z * COS_T),
        ]
    }
}

impl Default for ImuConverter {
    fn default() -> Self {
        ImuConverter::new(&ImuCalibration::default())
    }
}

/// Rotate by the Pro Controller's sensor mounting tilt, 9.67 deg about Y.
pub fn tilt(x: f64, y: f64, z: f64) -> (f64, f64, f64) {
    (x * COS_T - z * SIN_T, y, x * SIN_T + z * COS_T)
}

/// Samples the resampler keeps: a fixed ring, no allocation. 128 samples cover the 50 ms history up to
/// 2.5 kHz; beyond that the oldest samples drop early (interpolation only ever needs the newest ones).
pub const RESAMPLER_CAPACITY: usize = 128;
const MASK: usize = RESAMPLER_CAPACITY - 1;

/// Linear interpolation of timestamped IMU samples into a 3-sample window.
///
/// `window()` returns the stream at end-10 ms, end-5 ms and end, oldest first. `end` is the time of the
/// newest sample: the window is anchored to it, not to a fixed grid, so the newest value sent is the
/// newest value the pad produced and nothing is delayed on the PC. Once no sample has arrived for
/// [`IMU_STALL`] of wall time, `end` moves on with the wall clock instead (so the window ends up
/// holding the last sample), and it never moves backward. A stalled window has gyro 0 in all 3 samples
/// (a held gyro would keep turning the Switch's camera) and keeps the last accel. Before the first
/// sample and after the last one the nearest sample is held.
#[derive(Debug, Clone)]
pub struct ImuResampler {
    period: f64,
    times: [f64; RESAMPLER_CAPACITY],
    samples: [Sample; RESAMPLER_CAPACITY],
    start: usize,
    len: usize,
    last_arrival: f64,
    /// Newest window end returned so far.
    end: f64,
}

impl Default for ImuResampler {
    fn default() -> Self {
        ImuResampler::new(IMU_PERIOD)
    }
}

impl ImuResampler {
    pub fn new(period: f64) -> Self {
        ImuResampler {
            period,
            times: [0.0; RESAMPLER_CAPACITY],
            samples: [[0; 6]; RESAMPLER_CAPACITY],
            start: 0,
            len: 0,
            last_arrival: 0.0,
            end: f64::NEG_INFINITY,
        }
    }

    fn slot(&self, i: usize) -> usize {
        (self.start + i) & MASK
    }

    fn time(&self, i: usize) -> f64 {
        self.times[self.slot(i)]
    }

    fn sample(&self, i: usize) -> Sample {
        self.samples[self.slot(i)]
    }

    fn drop_oldest(&mut self) {
        self.start = (self.start + 1) & MASK;
        self.len -= 1;
    }

    /// Add a sample taken at time `t` (seconds on the timeline of `window`'s `now`). `arrival` is when
    /// it was received; the stall test uses it, since `t` may trail the arrival time.
    pub fn push(&mut self, t: f64, sample: Sample, arrival: f64) {
        self.last_arrival = arrival;
        if self.len > 0 && t <= self.time(self.len - 1) {
            // Same instant: the newest value wins.
            let j = self.slot(self.len - 1);
            self.samples[j] = sample;
            return;
        }
        if self.len == RESAMPLER_CAPACITY {
            self.drop_oldest();
        }
        let j = self.slot(self.len);
        self.times[j] = t;
        self.samples[j] = sample;
        self.len += 1;
        while self.len > 2 && self.time(1) < t - HISTORY {
            self.drop_oldest();
        }
    }

    /// [`push`](Self::push) with `arrival == t`.
    pub fn push_at(&mut self, t: f64, sample: Sample) {
        self.push(t, sample, t);
    }

    /// The 3-sample window for time `now`, oldest first.
    pub fn window(&mut self, now: f64) -> [Sample; 3] {
        if self.len == 0 {
            return [NEUTRAL_IMU; 3];
        }
        let mut end = self.time(self.len - 1);
        let since = now - self.last_arrival;
        let stalled = since > IMU_STALL;
        if stalled {
            end += since - IMU_STALL;
        }
        if end < self.end {
            end = self.end;
        }
        self.end = end;
        let p = self.period;
        let mut out = [self.at(end - 2.0 * p), self.at(end - p), self.at(end)];
        if stalled {
            // A held gyro value is a constant rotation to the Switch (the camera keeps turning); a held
            // accel is just "the pad is where it was". Gyro goes to 0.
            for s in &mut out {
                s[3] = 0;
                s[4] = 0;
                s[5] = 0;
            }
        }
        out
    }

    /// No new sample has arrived for longer than [`IMU_STALL`] at `now` (what the UI shows as "IMU stalled").
    pub fn is_stalled(&self, now: f64) -> bool {
        self.len > 0 && now - self.last_arrival > IMU_STALL
    }

    /// The newest sample, or the neutral one before the first.
    pub fn newest(&self) -> Sample {
        if self.len == 0 {
            NEUTRAL_IMU
        } else {
            self.sample(self.len - 1)
        }
    }

    /// Newest window end returned so far (`-inf` before the first window).
    pub fn end(&self) -> f64 {
        self.end
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn at(&self, t: f64) -> Sample {
        if t <= self.time(0) {
            return self.sample(0);
        }
        if t >= self.time(self.len - 1) {
            return self.sample(self.len - 1);
        }
        let mut i = self.len - 2;
        while self.time(i) > t {
            i -= 1;
        }
        let (t0, t1) = (self.time(i), self.time(i + 1));
        let (a, b) = (self.sample(i), self.sample(i + 1));
        let f = (t - t0) / (t1 - t0);
        let mut out = [0i16; 6];
        for k in 0..6 {
            let (x, y) = (i32::from(a[k]), i32::from(b[k]));
            out[k] = (f64::from(x) + f64::from(y - x) * f).round_ties_even() as i16;
        }
        out
    }
}

/// Places each pad report on the local clock timeline.
///
/// Uses the pad's own sensor timestamp when it behaves: a report burst drained from the OS queue then
/// keeps the pad's real spacing instead of one arrival time. The device clock is mapped by an offset
/// that never lets a report lie in the future (so it settles on the lowest latency seen) and is
/// dropped for good, falling back to arrival time, when it misbehaves: repeated or implausibly large
/// steps (a constant or garbage field), or a rate that disagrees with the PC clock. Use
/// [`stamp`](Self::stamp) once per report, in order.
#[derive(Debug, Clone)]
pub struct ImuClock {
    pub use_device: bool,
    pub good: u64,
    pub bad: u64,
    last_ticks: Option<u32>,
    /// Unwrapped device time since the first report.
    dev_s: f64,
    /// Local time of device time 0.
    anchor: f64,
    /// (device s, local s) at the last rate check.
    win: (f64, f64),
    /// Lowest (arrival - device s) since the last rate check.
    win_min: f64,
    last_arrival: f64,
}

impl Default for ImuClock {
    fn default() -> Self {
        ImuClock::new()
    }
}

impl ImuClock {
    /// Seconds between two reports; more (or 0) counts as a bad step.
    pub const MAX_STEP: f64 = 0.1;
    /// Seconds a mapped time may trail arrival before it is re-anchored.
    pub const MAX_LAG: f64 = 0.5;
    /// Good steps between two rate checks.
    pub const RATE_WINDOW: u64 = 128;
    /// Accepted device-seconds per PC-second.
    pub const RATE_LIMITS: (f64, f64) = (0.8, 1.25);

    pub fn new() -> Self {
        ImuClock {
            use_device: true,
            good: 0,
            bad: 0,
            last_ticks: None,
            dev_s: 0.0,
            anchor: 0.0,
            win: (0.0, 0.0),
            win_min: f64::INFINITY,
            last_arrival: 0.0,
        }
    }

    /// Local time of the report that arrived at `arrival`.
    pub fn stamp(&mut self, arrival: f64, s: &PadState) -> f64 {
        let ticks = match s.timestamp {
            Some(t) if self.use_device && s.ts_unit > 0.0 && s.ts_wrap > 0 => t,
            _ => return arrival,
        };
        let Some(last_ticks) = self.last_ticks else {
            self.last_ticks = Some(ticks);
            self.last_arrival = arrival;
            self.anchor = arrival;
            self.win = (0.0, arrival);
            return arrival;
        };
        let gap = arrival - self.last_arrival;
        self.last_arrival = arrival;
        let delta = (i64::from(ticks) - i64::from(last_ticks)).rem_euclid(s.ts_wrap as i64);
        self.last_ticks = Some(ticks);
        let dt = delta as f64 * s.ts_unit;
        self.dev_s += dt;
        if gap > s.ts_wrap as f64 * s.ts_unit / 2.0 {
            // A stall longer than half the counter period: the step is aliased and says nothing about
            // the pad. Resync without counting it as bad.
            self.anchor = arrival - self.dev_s;
            self.win = (self.dev_s, arrival);
            self.win_min = f64::INFINITY;
            return arrival;
        }
        if delta == 0 || dt > Self::MAX_STEP {
            self.bad += 1;
            if self.bad >= 4 && self.bad * 8 > self.good {
                self.use_device = false;
            }
            self.anchor = arrival - self.dev_s; // resync on this arrival
            self.win_min = f64::INFINITY;
            return arrival;
        }
        self.good += 1;
        let offset = arrival - self.dev_s;
        self.win_min = self.win_min.min(offset);
        let mut t = self.anchor + self.dev_s;
        if t > arrival {
            self.anchor -= t - arrival;
            t = arrival;
        } else if arrival - t > Self::MAX_LAG {
            self.anchor += arrival - t;
            self.win_min = offset;
            t = arrival;
        }
        if self.good.is_multiple_of(Self::RATE_WINDOW) {
            let (dev0, loc0) = self.win;
            let real = arrival - loc0;
            if real > 0.0
                && !(Self::RATE_LIMITS.0..=Self::RATE_LIMITS.1)
                    .contains(&((self.dev_s - dev0) / real))
            {
                self.use_device = false;
            }
            self.win = (self.dev_s, arrival);
            // Follow the lowest offset both ways: a pad clock slower than the PC's makes
            // arrival - device time creep up, and the anchor must creep with it.
            self.anchor = self.win_min;
            self.win_min = f64::INFINITY;
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::Converter;
    use crate::parse::{parse_calibration, DS4_TS_UNIT, DS4_TS_WRAP, DS_TS_UNIT, DS_TS_WRAP};
    use crate::testkit::reports::CalReport;
    use procon_protocol::INPUT_LEN;

    fn near(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    /// plus/minus = +-8192, bias 0: 1 G = 8192 LSB, gyro 1080/16384 dps per LSB.
    fn flat_converter() -> ImuConverter {
        ImuConverter::new(&parse_calibration(&CalReport::default().build(), false))
    }

    fn imu_from(payload: &[u8; INPUT_LEN]) -> [Sample; 3] {
        let v = |k: usize| i16::from_le_bytes([payload[9 + 2 * k], payload[10 + 2 * k]]);
        std::array::from_fn(|s| std::array::from_fn(|c| v(6 * s + c)))
    }

    fn ds_state(ts: Option<u32>, gyro: [i16; 3]) -> PadState {
        PadState {
            gyro,
            accel: [0, 8192, 0],
            timestamp: ts,
            ts_unit: DS_TS_UNIT,
            ts_wrap: DS_TS_WRAP,
            ..PadState::default()
        }
    }

    /// Report i of a pad streaming every 4 ms: gyro y rises 100 raw counts per report.
    fn ramp_state(i: u32) -> PadState {
        ds_state(
            Some((f64::from(i) * 0.004 / DS_TS_UNIT).round_ties_even() as u32),
            [0, (100 * i) as i16, 0],
        )
    }

    // ---------------------------------------------------------------------- IMU

    #[test]
    fn resting_flat_gives_mounting_tilt_values() {
        // A flat Pro Controller reads (-688, 0, 4038), not (0, 0, 4096): 9.67 deg tilt about Y.
        let imu = flat_converter().convert([0, 0, 0], [0, 8192, 0]);
        assert_eq!(imu, [-688, 0, 4038, 0, 0, 0]);
        assert_eq!(NEUTRAL_IMU, [-688, 0, 4038, 0, 0, 0]);
        assert_eq!(imu, NEUTRAL_IMU);
    }

    #[test]
    fn tilt_formula() {
        let t = 9.67f64.to_radians();
        let (x, y, z) = tilt(1000.0, 7.0, 2000.0);
        assert!(near(x, 1000.0 * t.cos() - 2000.0 * t.sin(), 1e-9));
        assert_eq!(y, 7.0);
        assert!(near(z, 1000.0 * t.sin() + 2000.0 * t.cos(), 1e-9));
    }

    #[test]
    fn accel_axis_signs() {
        let c = flat_converter();
        // PS +x (right) -> Switch Y negative (Y is not tilted)
        assert_eq!(c.convert([0; 3], [8192, 0, 0])[..3], [0, -4096, 0]);
        assert_eq!(c.convert([0; 3], [-8192, 0, 0])[..3], [0, 4096, 0]);
        // PS +z (toward player) -> Switch X negative, then tilted: (-cos, 0, -sin) * 4096
        assert_eq!(c.convert([0; 3], [0, 0, 8192])[..3], [-4038, 0, -688]);
        // PS -y (upside down) -> Switch Z negative, tilted: (+sin, 0, -cos) * 4096
        assert_eq!(c.convert([0; 3], [0, -8192, 0])[..3], [688, 0, -4038]);
    }

    #[test]
    fn gyro_scale_and_signs() {
        let c = flat_converter();
        let (cos_t, sin_t) = (9.67f64.to_radians().cos(), 9.67f64.to_radians().sin());
        let dps_per_lsb: f64 = 1080.0 / 16384.0;
        let raw = (100.0 / dps_per_lsb).round_ties_even() as i16; // about 100 dps
        let expect = 100.0 * 13371.0 / 936.0;
        let g = |v: [i16; 3]| c.convert(v, [0; 3]);
        // turning left (counter-clockwise seen from above) = +yaw = PS +y -> Switch +Z (then tilted)
        let imu = g([0, raw, 0]);
        assert_eq!(imu[4], 0);
        assert!(near(f64::from(imu[3]), -expect * sin_t, 3.0));
        assert!(near(f64::from(imu[5]), expect * cos_t, 3.0));
        // PS +x -> Switch Y negative (not tilted)
        let imu = g([raw, 0, 0]);
        assert!(near(f64::from(imu[4]), -expect, 3.0) && imu[3] == 0 && imu[5] == 0);
        // PS +z -> Switch X negative (then tilted)
        let imu = g([0, 0, raw]);
        assert!(near(f64::from(imu[3]), -expect * cos_t, 3.0) && imu[4] == 0);
        assert!(near(f64::from(imu[5]), -expect * sin_t, 3.0));
    }

    fn biased_cal() -> ImuCalibration {
        parse_calibration(
            &CalReport {
                gyro_bias: [20, -10, 5],
                speed: [540, 540],
                accel: [[8192, -8192], [8300, -8100], [8192, -8192]],
                ..Default::default()
            }
            .build(),
            false,
        )
    }

    #[test]
    fn calibration_bias_and_scale_applied() {
        let cal = biased_cal();
        assert!(cal.from_device);
        let c = ImuConverter::new(&cal);
        // accel y: bias 100, range 16400 -> raw 8300 is exactly 1 G
        assert_eq!(
            c.convert([20, -10, 5], [0, 8300, 0]),
            [-688, 0, 4038, 0, 0, 0]
        );
        // gyro at bias reads zero
        assert_eq!(c.convert([20, -10, 5], [0, 0, 0])[3..], [0, 0, 0]);
        // a miscalibrated accel (range 18000) scales by 2 G / range
        let cal2 = parse_calibration(
            &CalReport {
                accel: [[9000, -9000]; 3],
                ..Default::default()
            }
            .build(),
            false,
        );
        let az = ImuConverter::new(&cal2).convert([0; 3], [0, 8192, 0])[2];
        assert!(near(
            f64::from(az),
            4096.0 * 9.67f64.to_radians().cos() * 16384.0 / 18000.0,
            2.0
        ));
    }

    #[test]
    fn ds4_bluetooth_calibration_order() {
        let cal = parse_calibration(
            &CalReport {
                report_id: 0x05,
                ds4_bluetooth: true,
                gyro_plus: [8000, 8200, 8400],
                gyro_minus: [-8000, -8200, -8400],
                ..Default::default()
            }
            .build(),
            true,
        );
        assert!(cal.from_device);
        assert!(near(cal.gyro_dps_per_lsb[0], 1080.0 / 16000.0, 1e-9));
        assert!(near(cal.gyro_dps_per_lsb[1], 1080.0 / 16400.0, 1e-9));
        assert!(near(cal.gyro_dps_per_lsb[2], 1080.0 / 16800.0, 1e-9));
        let usb = parse_calibration(
            &CalReport {
                report_id: 0x02,
                length: 37,
                gyro_plus: [8000, 8200, 8400],
                gyro_minus: [-8000, -8200, -8400],
                ..Default::default()
            }
            .build(),
            false,
        );
        assert_eq!(usb.gyro_dps_per_lsb, cal.gyro_dps_per_lsb);
    }

    #[test]
    fn bad_calibration_falls_back_to_nominal() {
        let nominal = ImuCalibration::default();
        let mut short = vec![0x05];
        short.extend([0u8; 10]);
        assert_eq!(parse_calibration(&short, false), nominal); // too short
        assert!(!parse_calibration(&[0; 41], false).from_device); // all zero
        let broken = CalReport {
            accel: [[100, -100]; 3],
            ..Default::default()
        }
        .build(); // absurd scale
        assert!(!parse_calibration(&broken, false).from_device);
        // nominal: 8192 LSB = 1 G, 16 LSB = 1 dps
        let imu = ImuConverter::new(&nominal).convert([0, 160, 0], [0, 8192, 0]);
        assert_eq!(imu[2], 4038);
        assert!(near(
            f64::from(imu[5]),
            10.0 * 13371.0 / 936.0 * 9.67f64.to_radians().cos(),
            1.0
        ));
    }

    #[test]
    fn imu_saturates_instead_of_wrapping() {
        let c = ImuConverter::new(&ImuCalibration {
            gyro_dps_per_lsb: [1.0; 3],
            accel_g_per_lsb: [1.0; 3],
            ..ImuCalibration::default()
        });
        let hi = c.convert([0, 32767, 0], [0, 32767, 0]);
        assert_eq!((hi[2], hi[5]), (32767, 32767));
        let lo = c.convert([0, -32768, 0], [0, -32768, 0]);
        assert_eq!((lo[2], lo[5]), (-32768, -32768));
    }

    #[test]
    fn unrolled_imu_conversion_matches_the_plain_formula() {
        let cal = biased_cal();
        let c = ImuConverter::new(&cal);
        let mut seed = 5u64;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) % 65536) as i32 - 32768
        };
        for _ in 0..300 {
            let g = [next() as i16, next() as i16, next() as i16];
            let a = [next() as i16, next() as i16, next() as i16];
            let gd: Vec<f64> = (0..3)
                .map(|i| (f64::from(g[i]) - cal.gyro_bias[i]) * cal.gyro_dps_per_lsb[i])
                .collect();
            let ad: Vec<f64> = (0..3)
                .map(|i| (f64::from(a[i]) - cal.accel_bias[i]) * cal.accel_g_per_lsb[i])
                .collect();
            let (ax, ay, az) = tilt(-ad[2], -ad[0], ad[1]);
            let (gx, gy, gz) = tilt(-gd[2], -gd[0], gd[1]);
            let want = [
                s16(ax * 4096.0),
                s16(ay * 4096.0),
                s16(az * 4096.0),
                s16(gx * GYRO_LSB_PER_DPS),
                s16(gy * GYRO_LSB_PER_DPS),
                s16(gz * GYRO_LSB_PER_DPS),
            ];
            let got = c.convert(g, a);
            assert!(
                got.iter()
                    .zip(want)
                    .all(|(p, q)| (i32::from(*p) - i32::from(q)).abs() <= 1),
                "{got:?} vs {want:?}"
            );
        }
    }

    // --------------------------------------------------- IMU resampling and timing

    /// A sample whose first field is `x` (the tests below use it as a time or a counter).
    fn v(x: i16) -> Sample {
        [x, 0, 0, 0, 0, 0]
    }

    fn firsts(w: [Sample; 3]) -> [i16; 3] {
        w.map(|s| s[0])
    }

    #[test]
    fn resampler_window_is_anchored_to_the_newest_sample() {
        let base = 100.0;
        let mut r = ImuResampler::default();
        assert_eq!(r.window(base), [NEUTRAL_IMU; 3]); // nothing received yet
        for i in 0..20 {
            // 4 ms spacing, value = t in units of 10 us
            let t = base + 0.004 * f64::from(i);
            r.push_at(t, v(((t - base) * 1e5).round_ties_even() as i16));
        }
        // newest sample at 76 ms: the window is t-10, t-5, t = 66, 71, 76 ms, oldest first
        assert_eq!(firsts(r.window(base + 0.076)), [6600, 7100, 7600]);
        assert_eq!(firsts(r.window(base + 0.080)), [6600, 7100, 7600]); // 4 ms later, no new sample
        r.push(base + 0.080, v(8000), base + 0.080);
        assert_eq!(firsts(r.window(base + 0.080)), [7000, 7500, 8000]); // slid with the newest sample
    }

    #[test]
    fn resampler_newest_value_is_the_newest_sample_whatever_the_timing() {
        // No fixed grid: with irregular spacing (jitter, a late report) the window still ends exactly on
        // the newest sample, so the PC adds no IMU delay.
        let mut r = ImuResampler::default();
        let mut t = 7.0;
        let gaps = [
            0.0041, 0.0039, 0.0052, 0.0033, 0.0047, 0.0040, 0.0061, 0.0030,
        ];
        for (i, gap) in gaps.iter().cycle().take(32).enumerate() {
            t += gap;
            r.push_at(t, v(i as i16));
            let w = r.window(t);
            assert_eq!(w[2], v(i as i16)); // newest sample, untouched
            if i >= 6 {
                // enough history for t-10 ms: the older two are earlier samples, in order
                assert!(w[0][0] <= w[1][0] && w[1][0] <= w[2][0] && w[0][0] < w[2][0]);
            }
        }
    }

    #[test]
    fn resampler_window_samples_are_5ms_apart_in_time() {
        let mut r = ImuResampler::default();
        for i in 0..30 {
            // value = t in units of 10 us, linear in time
            let t = 3.0 + 0.0043 * f64::from(i);
            r.push_at(t, v(((t - 3.0) * 1e5).round_ties_even() as i16));
        }
        let w = r.window(3.0 + 0.0043 * 29.0);
        let newest = (0.0043f64 * 29.0 * 1e5).round_ties_even() as i16;
        assert_eq!(firsts(w), [newest - 1000, newest - 500, newest]);
    }

    #[test]
    fn resampler_stalled_window_moves_with_the_wall_clock_and_never_back() {
        let mut r = ImuResampler::default();
        for i in 0..10 {
            r.push(
                5.0 + 0.004 * f64::from(i),
                v(100 * i as i16),
                5.0 + 0.004 * f64::from(i),
            );
        }
        let last = 5.0 + 0.004 * 9.0;
        assert_eq!(r.window(last + 0.015)[2][0], 900); // 15 ms silent: still the newest sample
        let stalled = r.window(last + 0.040); // 40 ms silent: end moved on 20 ms
        assert_eq!(stalled[2], [900, 0, 0, 0, 0, 0]); // holds the last value
        assert!(near(r.end(), last + 0.020, 1e-9));
        r.push_at(last + 0.041, v(1000)); // the stream returns
        assert_eq!(r.window(last + 0.041)[2], v(1000));
        assert!(r.end() >= last + 0.020); // never backward
    }

    #[test]
    fn resampler_holds_last_value_when_stream_stalls_and_at_start() {
        let mut r = ImuResampler::default();
        r.push_at(5.0, v(7));
        assert_eq!(r.window(5.0), [v(7); 3]); // one sample: held
        r.push_at(5.004, v(11));
        r.push_at(5.008, v(15));
        assert_eq!(r.window(5.5), [v(15); 3]); // stalled for 0.5 s: hold
        r.push_at(5.008, v(16)); // same instant: newest wins
        assert_eq!(r.window(5.5)[2], v(16));
    }

    #[test]
    fn resampler_stall_returns_gyro_0_in_all_3_samples_and_keeps_the_accel() {
        let mut r = ImuResampler::default();
        for i in 0..10 {
            let t = 5.0 + 0.004 * f64::from(i);
            r.push(t, [100 * i as i16, -50, 4000, 300 + i as i16, -400, 500], t);
        }
        let last = 5.0 + 0.004 * 9.0;
        let live = r.window(last + 0.015); // 15 ms: not a stall yet
        assert!(live.iter().all(|s| s[3..] != [0, 0, 0]));
        for wait in [0.0201, 0.05, 3.0] {
            // beyond IMU_STALL, however long
            let w = r.window(last + wait);
            assert!(w.iter().all(|s| s[3..] == [0, 0, 0]));
            assert_eq!(w[2][..3], [900, -50, 4000]); // accel of the newest sample
            assert!(w.iter().all(|s| s[1..3] == [-50, 4000]));
        }
        r.push(last + 5.1, [1000, -50, 4000, 301, -400, 500], last + 5.1); // the stream returns
        assert_eq!(r.window(last + 5.1)[2], [1000, -50, 4000, 301, -400, 500]);
    }

    #[test]
    fn resampler_stall_with_a_single_sample_keeps_accel_and_zeroes_gyro() {
        let mut r = ImuResampler::default();
        r.push(1.0, [7, 8, 9, 10, 11, 12], 1.0);
        assert_eq!(r.window(1.01), [[7, 8, 9, 10, 11, 12]; 3]);
        assert_eq!(r.window(1.05), [[7, 8, 9, 0, 0, 0]; 3]);
    }

    #[test]
    fn resampler_ring_keeps_only_the_recent_history_and_survives_overflow() {
        let mut r = ImuResampler::default();
        // 250 Hz for 2 s: the 50 ms history is about 13 samples, far below the 128 slots
        for i in 0..500 {
            r.push_at(1.0 + 0.004 * f64::from(i), v(i as i16));
        }
        assert!(r.len() <= 15, "{}", r.len());
        // 5 kHz: 250 samples fall inside the 50 ms history, more than the 128 slots, so the oldest drop
        let mut r = ImuResampler::default();
        for i in 0..1000 {
            r.push_at(1.0 + 0.0002 * f64::from(i), v(i as i16));
        }
        assert!(r.len() <= RESAMPLER_CAPACITY);
        assert_eq!(r.newest(), v(999));
        assert_eq!(r.window(1.0 + 0.0002 * 999.0)[2], v(999));
    }

    #[test]
    fn resampler_newest_before_any_sample_is_neutral() {
        let r = ImuResampler::default();
        assert!(r.is_empty());
        assert_eq!(r.newest(), NEUTRAL_IMU);
        assert!(!r.is_stalled(100.0));
    }

    // -------------------------------------------------------------------- clock

    #[test]
    fn clock_burst_keeps_the_pads_own_spacing() {
        let mut clk = ImuClock::new();
        let base = 50.0;
        let mut times: Vec<f64> = (0..50)
            .map(|i| clk.stamp(base + 0.004 * f64::from(i), &ramp_state(i)))
            .collect();
        // a stall, then 5 queued reports arrive together
        let burst_arrival = base + 0.004 * 54.0;
        times.extend((50..55).map(|i| clk.stamp(burst_arrival, &ramp_state(i))));
        assert!(clk.use_device);
        assert!(times.windows(2).all(|w| w[0] <= w[1]), "sorted");
        for (i, t) in times.iter().enumerate() {
            assert!(near(*t, base + 0.004 * i as f64, 1e-6), "{i}: {t}");
        }
        assert!(times.iter().all(|t| *t <= burst_arrival + 1e-9));
    }

    #[test]
    fn clock_handles_counter_wrap() {
        let mut clk = ImuClock::new();
        let (unit, step) = (DS4_TS_UNIT, 0.004);
        let times: Vec<f64> = (0..30)
            .map(|i| {
                let st = PadState {
                    timestamp: Some(
                        ((65000.0 + (f64::from(i) * step / unit).round_ties_even()) as u32) % 65536,
                    ),
                    ts_unit: unit,
                    ts_wrap: DS4_TS_WRAP,
                    ..PadState::default()
                };
                clk.stamp(10.0 + step * f64::from(i), &st)
            })
            .collect();
        assert!(clk.use_device);
        assert!(times.windows(2).all(|w| near(w[1] - w[0], step, 1e-6)));
    }

    #[test]
    fn clock_falls_back_to_arrival_when_timestamp_is_constant() {
        let mut clk = ImuClock::new();
        let arrivals: Vec<f64> = (0..10).map(|i| 20.0 + 0.004 * f64::from(i)).collect();
        let got: Vec<f64> = arrivals
            .iter()
            .map(|a| clk.stamp(*a, &ds_state(Some(0), [0; 3])))
            .collect();
        assert_eq!(got, arrivals);
        assert!(!clk.use_device);
    }

    #[test]
    fn clock_falls_back_when_timestamp_rate_disagrees_with_pc_clock() {
        let mut clk = ImuClock::new();
        for i in 0..140 {
            // the pad claims 4 ms per report, reports arrive every 8 ms
            clk.stamp(30.0 + 0.008 * f64::from(i), &ramp_state(i));
        }
        assert!(!clk.use_device);
        assert_eq!(clk.stamp(40.0, &ramp_state(500)), 40.0); // arrival time from now on
    }

    #[test]
    fn clock_without_timestamps_uses_arrival() {
        let mut clk = ImuClock::new();
        assert_eq!(clk.stamp(3.25, &PadState::default()), 3.25);
        assert!(clk.use_device);
    }

    #[test]
    fn clock_resyncs_after_a_stall_longer_than_one_timestamp_wrap() {
        let mut clk = ImuClock::new();
        let (unit, step) = (DS4_TS_UNIT, 0.004); // the DS4 counter wraps every 349.5 ms
        let mut dev = 0.0f64;
        let mut arrival = 70.0f64;
        for i in 0..400 {
            if i == 100 {
                arrival += 0.4; // stall: 400 ms, aliases to a 50 ms step
                dev += 0.4;
            }
            let st = PadState {
                timestamp: Some(((dev / unit).round_ties_even() as u64 % DS4_TS_WRAP) as u32),
                ts_unit: unit,
                ts_wrap: DS4_TS_WRAP,
                ..PadState::default()
            };
            let t = clk.stamp(arrival, &st);
            assert!(t <= arrival + 1e-9);
            arrival += step;
            dev += step;
        }
        assert!(clk.use_device);
        assert_eq!(clk.bad, 0);
    }

    /// The pad's clock runs `ppm` parts per million fast (+) or slow (-) against the PC's. A slow clock
    /// used to lag further behind arrival until the window read as stalled. 1200 s in release, 120 s in
    /// debug builds (`cargo test --release imu_drift` runs the full length).
    fn drift_never_stalls_the_imu_window(ppm: f64) {
        let total = if cfg!(debug_assertions) {
            120.0
        } else {
            1200.0
        };
        let mut conv = Converter::with_defaults();
        let step = 0.004;
        let (base, scale) = (500.0, 1.0 + ppm * 1e-6);
        let (mut ident, mut n) = (0u32, 0u32);
        let mut clk = ImuClock::new(); // same stream: its mapped time must keep up with arrival
        for i in 0..(total / step) as u32 {
            let arrival = base + step * f64::from(i);
            let ticks =
                (f64::from(i) * step * scale / DS_TS_UNIT).round_ties_even() as u64 % (1 << 32);
            let st = ds_state(Some(ticks as u32), [0, (100 * (i % 100) + 1) as i16, 0]);
            conv.update(&st, arrival);
            let lag = arrival - clk.stamp(arrival, &st);
            assert!(lag < 0.005, "lag {lag} at report {i}");
            if i % 2 == 0 {
                let w = imu_from(&conv.payload(arrival));
                n += 1;
                ident += u32::from(w[0] == w[1] && w[1] == w[2]);
            }
        }
        // the whole stream ran: 1200 s / 4 ms = 300000 reports (30000 in debug builds), payload on every second
        assert_eq!(n, (total / step) as u32 / 2);
        assert!(conv.clock.use_device);
        assert!(
            f64::from(ident) < 0.01 * f64::from(n),
            "{ppm} ppm: {ident} of {n} identical windows"
        );
    }

    #[test]
    fn imu_drift_0_ppm_never_stalls_the_imu_window() {
        drift_never_stalls_the_imu_window(0.0);
    }

    #[test]
    fn imu_drift_plus_30_ppm_never_stalls_the_imu_window() {
        drift_never_stalls_the_imu_window(30.0);
    }

    #[test]
    fn imu_drift_minus_30_ppm_never_stalls_the_imu_window() {
        drift_never_stalls_the_imu_window(-30.0);
    }
}
