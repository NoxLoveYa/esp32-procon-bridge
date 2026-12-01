//! PlayStation pad state -> Nintendo Switch Pro Controller values: buttons, sticks, and the
//! [`Converter`] that turns pad reports into INPUT payloads. The IMU parts live
//! in [`crate::imu`], rumble in [`crate::rumble`]). Output matches PROTOCOL.md INPUT (0x10).
//!
//! Timing: the Switch wants 3 samples 5 ms apart per report. Each INPUT frame carries the pad's IMU
//! stream interpolated at t-10 ms, t-5 ms and t, oldest first, where t is the time of the newest pad
//! sample (`ImuResampler`, `ImuClock`). The window is anchored to the newest sample, not to a fixed grid,
//! so the PC adds no IMU delay.

use procon_protocol::{pack_imu, pack_stick, INPUT_LEN};
use serde::{Deserialize, Serialize};

use crate::imu::{ImuClock, ImuConverter, ImuResampler, Sample};
use crate::parse::{ImuCalibration, PadState};
use crate::touch::{combine, ClickMode, TargetStick, TouchCfg, TouchLive, TouchMode, TouchStick};

/// The firmware's stick calibration: center 2048, +-0x700 to the edges.
pub const STICK_CENTER: i32 = 2048;
pub const STICK_RANGE: i32 = 0x700;

/// Button layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// Bottom/right/left/top stay in place: Cross->B Circle->A Square->Y Triangle->X.
    #[default]
    Positional,
    /// Labels: Cross->A Circle->B Square->X Triangle->Y.
    Label,
}

impl Layout {
    pub const fn name(self) -> &'static str {
        match self {
            Layout::Positional => "positional",
            Layout::Label => "label",
        }
    }
}

// Pro Controller report bytes (PROTOCOL.md button bits).
const R_Y: u8 = 0x01;
const R_X: u8 = 0x02;
const R_B: u8 = 0x04;
const R_A: u8 = 0x08;
const R_R: u8 = 0x40;
const R_ZR: u8 = 0x80;
const S_MINUS: u8 = 0x01;
const S_PLUS: u8 = 0x02;
const S_RSTICK: u8 = 0x04;
const S_LSTICK: u8 = 0x08;
const S_HOME: u8 = 0x10;
const S_CAPTURE: u8 = 0x20;
const L_DOWN: u8 = 0x01;
const L_UP: u8 = 0x02;
const L_RIGHT: u8 = 0x04;
const L_LEFT: u8 = 0x08;
const L_L: u8 = 0x40;
const L_ZL: u8 = 0x80;

/// Default L2/R2 analog value that counts as ZL/ZR.
pub const DEFAULT_TRIGGER_THRESHOLD: u8 = 30;

/// hat value -> d-pad bits of the left byte (up, right, down, left).
const fn hat_bits(hat: u8) -> u8 {
    match hat {
        0 => L_UP,
        1 => L_UP | L_RIGHT,
        2 => L_RIGHT,
        3 => L_RIGHT | L_DOWN,
        4 => L_DOWN,
        5 => L_DOWN | L_LEFT,
        6 => L_LEFT,
        7 => L_UP | L_LEFT,
        _ => 0,
    }
}

/// 3 button bytes (right, shared, left) of a Pro Controller 0x30 report.
pub fn map_buttons(s: &PadState, layout: Layout, trigger_threshold: u8) -> [u8; 3] {
    let face = match layout {
        Layout::Label => [
            (s.cross, R_A),
            (s.circle, R_B),
            (s.square, R_X),
            (s.triangle, R_Y),
        ],
        Layout::Positional => [
            (s.cross, R_B),
            (s.circle, R_A),
            (s.square, R_Y),
            (s.triangle, R_X),
        ],
    };
    let mut right = 0u8;
    let mut left = 0u8;
    let mut shared = 0u8;
    for (pressed, bit) in face {
        if pressed {
            right |= bit;
        }
    }
    if s.r1 {
        right |= R_R;
    }
    if s.r2 >= trigger_threshold || s.r2_digital {
        right |= R_ZR;
    }
    if s.l1 {
        left |= L_L;
    }
    if s.l2 >= trigger_threshold || s.l2_digital {
        left |= L_ZL;
    }
    if s.create {
        shared |= S_MINUS;
    }
    if s.options {
        shared |= S_PLUS;
    }
    if s.r3 {
        shared |= S_RSTICK;
    }
    if s.l3 {
        shared |= S_LSTICK;
    }
    if s.ps {
        shared |= S_HOME;
    }
    if s.touchpad {
        shared |= S_CAPTURE;
    }
    left |= hat_bits(s.hat);
    [right, shared, left]
}

/// The touchpad click in joystick mode: Capture stays as `map_buttons` made it, `none` drops it, `stick`
/// turns it into a press of the target stick.
fn apply_click(mut b: [u8; 3], s: &PadState, cfg: &TouchCfg) -> [u8; 3] {
    if cfg.click == ClickMode::Capture {
        return b;
    }
    // Capture is set by the touchpad press alone.
    b[1] &= !S_CAPTURE;
    if cfg.click == ClickMode::Stick && s.touchpad {
        b[1] |= match cfg.stick {
            TargetStick::Left => S_LSTICK,
            TargetStick::Right => S_RSTICK,
        };
    }
    b
}

/// 0..255 (128 = center) -> -1..1, exact at 0, 128 and 255.
const fn axis(v: usize) -> f64 {
    let d = v as f64 - 128.0;
    if v >= 128 {
        d / 127.0
    } else {
        d / 128.0
    }
}

const fn build_axis_table() -> [f64; 256] {
    let mut t = [0.0; 256];
    let mut v = 0;
    while v < 256 {
        t[v] = axis(v);
        v += 1;
    }
    t
}

/// `AXIS_F[v] = (v-128)/127` for v >= 128 else `(v-128)/128`: per-report work is two lookups.
pub static AXIS_F: [f64; 256] = build_axis_table();

/// PlayStation stick (0..255, up = 0) -> Switch 12-bit (center 2048, up = larger).
///
/// Full deflection maps to 2048 +- 1792 (the firmware's calibration range), clamped to 0..4095. The
/// default deadzone is 0 because the Switch applies its own; a non-zero radial deadzone is rescaled so
/// output rises smoothly from 0 at its edge. Deadzone 0 clamps the corner of the square range to the
/// unit circle (exact: `sqrt` is correctly rounded). Deadzone > 0 uses `hypot`; Python's `math.hypot`
/// is not the C one, so those results may differ by one count (the golden check allows it).
pub fn stick_to_switch(x: u8, y: u8, deadzone: f64) -> (i32, i32) {
    let (nx, ny) = stick_norm(x, y, deadzone);
    (to12(nx), to12(ny))
}

/// The normalised stick vector behind [`stick_to_switch`] (deadzone and unit-circle clamp applied, up =
/// +y), before the 12-bit rounding. The touchpad joystick mode combines its contribution here.
pub fn stick_norm(x: u8, y: u8, deadzone: f64) -> (f64, f64) {
    let mut nx = AXIS_F[usize::from(x)];
    let mut ny = -AXIS_F[usize::from(y)];
    if deadzone <= 0.0 {
        let m2 = nx * nx + ny * ny;
        if m2 > 1.0 {
            let k = 1.0 / m2.sqrt();
            nx *= k;
            ny *= k;
        }
        return (nx, ny);
    }
    let mag = nx.hypot(ny);
    if mag <= deadzone {
        nx = 0.0;
        ny = 0.0;
    } else {
        let k = ((mag - deadzone) / (1.0 - deadzone)).min(1.0) / mag;
        nx *= k;
        ny *= k;
    }
    (nx, ny)
}

/// -1..1 -> 12-bit stick value: `clamp(round_ties_even(2048 + n * 1792), 0, 4095)`.
pub fn to12(n: f64) -> i32 {
    let v = f64::from(STICK_CENTER) + n * f64::from(STICK_RANGE);
    v.round_ties_even().clamp(0.0, 4095.0) as i32
}

/// Round half to even and saturate to the i16 range (Python `_s16`).
pub fn s16(v: f64) -> i16 {
    v.round_ties_even().clamp(-32768.0, 32767.0) as i16
}

/// Conversion settings the supervisor sends to `bridge-input` (`InputCtl::Conv`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConvSettings {
    pub layout: Layout,
    /// 0 <= deadzone < 0.9.
    pub deadzone: f64,
    pub trigger_threshold: u8,
    /// Write rumble reports to the pad (when it can).
    pub rumble: bool,
    /// The touchpad: `mode` default leaves everything as it was.
    pub touch: TouchCfg,
}

impl Default for ConvSettings {
    fn default() -> Self {
        ConvSettings {
            layout: Layout::Positional,
            deadzone: 0.0,
            trigger_threshold: DEFAULT_TRIGGER_THRESHOLD,
            rumble: true,
            touch: TouchCfg::default(),
        }
    }
}

/// Turns [`PadState`] updates into INPUT payloads.
#[derive(Debug, Clone)]
pub struct Converter {
    pub layout: Layout,
    pub deadzone: f64,
    pub trigger_threshold: u8,
    pub imu: ImuConverter,
    pub clock: ImuClock,
    pub resampler: ImuResampler,
    /// The latest report fed in (or the neutral pad before the first).
    pub state: PadState,
    /// Buttons + sticks of the latest report, 9 bytes.
    head: [u8; 9],
    has_head: bool,
    fed: bool,
    /// (timestamp, gyro, accel) of the last report fed to the IMU path.
    last_sample: Option<(Option<u32>, [i16; 3], [i16; 3])>,
    /// The touchpad settings; nothing below runs unless `touch_cfg.mode` is joystick.
    pub touch_cfg: TouchCfg,
    touch: TouchStick,
    /// The touch stick contribution the current `head` was built with.
    touch_applied: [f64; 2],
}

impl Converter {
    pub fn new(cal: &ImuCalibration, layout: Layout, deadzone: f64, trigger_threshold: u8) -> Self {
        Converter {
            layout,
            deadzone,
            trigger_threshold,
            imu: ImuConverter::new(cal),
            clock: ImuClock::new(),
            resampler: ImuResampler::default(),
            state: PadState::default(),
            head: [0; 9],
            has_head: false,
            fed: false,
            last_sample: None,
            touch_cfg: TouchCfg::default(),
            touch: TouchStick::new(),
            touch_applied: [0.0; 2],
        }
    }

    /// Nominal calibration, positional layout, no deadzone, threshold 30.
    pub fn with_defaults() -> Self {
        Converter::new(
            &ImuCalibration::default(),
            Layout::Positional,
            0.0,
            DEFAULT_TRIGGER_THRESHOLD,
        )
    }

    /// Converter for a pad's calibration and the user's settings.
    pub fn from_settings(cal: &ImuCalibration, s: &ConvSettings) -> Self {
        let mut conv = Converter::new(cal, s.layout, s.deadzone, s.trigger_threshold);
        conv.touch_cfg = s.touch;
        conv
    }

    /// Change layout, deadzone, threshold and touchpad settings live; the head is rebuilt from the latest
    /// report now. Switching the touchpad mode starts its velocity state afresh.
    pub fn set_settings(&mut self, s: &ConvSettings) {
        self.layout = s.layout;
        self.deadzone = s.deadzone;
        self.trigger_threshold = s.trigger_threshold;
        if s.touch.mode != self.touch_cfg.mode {
            self.touch.reset();
            self.touch_applied = [0.0; 2];
        }
        self.touch_cfg = s.touch;
        if self.has_head {
            self.head = self.build_head(&self.state);
        }
    }

    fn joystick(&self) -> bool {
        self.touch_cfg.mode == TouchMode::Joystick
    }

    /// Feed one pad report; `arrival` is its clock time.
    pub fn update(&mut self, s: &PadState, arrival: f64) {
        self.state = *s;
        if self.joystick() {
            // Before the repeat check below: a repeat carries no motion, but the finger-up decay and
            // the smoothing must still run.
            self.touch.feed(arrival, s, &self.touch_cfg);
            self.touch_applied = self.touch.output(arrival);
        }
        self.head = self.build_head(s);
        self.has_head = true;
        self.fed = true;
        let sample = (s.timestamp, s.gyro, s.accel);
        if s.timestamp.is_some() && self.last_sample == Some(sample) {
            // The same sensor timestamp and the same IMU values again: not a new sample, a repeat (the
            // Omega receiver re-sends its last report byte for byte while the pad is off). It must not
            // refresh the resampler's last arrival, so once it has gone on for IMU_STALL of wall time
            // the window reads as stalled (gyro 0). It also stays out of ImuClock, where a zero step
            // would count against the pad clock. (A pad whose timestamp is constant but whose
            // gyro/accel still change is not caught here; ImuClock drops its timestamp and falls back
            // to arrival time.)
            return;
        }
        self.last_sample = Some(sample);
        let t = self.clock.stamp(arrival, s);
        self.resampler
            .push(t, self.imu.convert(s.gyro, s.accel), arrival);
    }

    fn build_head(&self, s: &PadState) -> [u8; 9] {
        let mut head = [0u8; 9];
        let mut buttons = map_buttons(s, self.layout, self.trigger_threshold);
        if self.joystick() {
            buttons = apply_click(buttons, s, &self.touch_cfg);
        }
        head[..3].copy_from_slice(&buttons);
        let (lx, ly) = self.stick(TargetStick::Left, s.lx, s.ly);
        head[3..6].copy_from_slice(&pack_stick(lx, ly));
        let (rx, ry) = self.stick(TargetStick::Right, s.rx, s.ry);
        head[6..9].copy_from_slice(&pack_stick(rx, ry));
        head
    }

    /// One stick of the head: the physical stick, plus the touchpad when this is its target stick.
    fn stick(&self, which: TargetStick, x: u8, y: u8) -> (i32, i32) {
        if !self.joystick() || self.touch_cfg.stick != which || self.touch_applied == [0.0; 2] {
            return stick_to_switch(x, y, self.deadzone);
        }
        let (nx, ny) = stick_norm(x, y, self.deadzone);
        let v = combine([nx, ny], self.touch_applied, self.touch_cfg.combine);
        (to12(v[0]), to12(v[1]))
    }

    /// The touchpad's contribution at `now` for the live view: `None` unless the mode is joystick.
    pub fn touch_live(&self, now: f64) -> Option<TouchLive> {
        self.joystick().then(|| self.touch.live(now))
    }

    /// INPUT payload (45 bytes) for the latest report; `now` only matters for a stalled stream.
    pub fn payload(&mut self, now: f64) -> [u8; INPUT_LEN] {
        if !self.has_head {
            // Nothing fed yet: neutral pad.
            self.head = self.build_head(&self.state);
            self.has_head = true;
        }
        if self.joystick() {
            // The stale guard: no report for 100 ms and the touch contribution reads 0.
            let applied = self.touch.output(now);
            if applied != self.touch_applied {
                self.touch_applied = applied;
                self.head = self.build_head(&self.state);
            }
        }
        let mut out = [0u8; INPUT_LEN];
        out[..9].copy_from_slice(&self.head);
        out[9..].copy_from_slice(&pack_imu(&self.resampler.window(now)));
        out
    }

    /// A report has been fed in (the keep-alive condition of the pump).
    pub fn has_state(&self) -> bool {
        self.fed
    }

    /// Buttons + sticks of the latest INPUT payload (9 bytes), the neutral head before the first report.
    pub fn head(&mut self) -> [u8; 9] {
        if !self.has_head {
            self.head = self.build_head(&self.state);
            self.has_head = true;
        }
        self.head
    }

    /// No new IMU sample for longer than the stall limit at `now` (the UI's "IMU stalled" badge).
    pub fn stalled(&self, now: f64) -> bool {
        self.resampler.is_stalled(now)
    }

    /// The newest IMU sample in Switch units.
    pub fn imu_newest(&self) -> Sample {
        self.resampler.newest()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imu::{COS_T, NEUTRAL_IMU, SIN_T};
    use crate::parse::{
        parse_calibration, parse_dualsense, parse_report, Format, DS_TS_UNIT, DS_TS_WRAP,
    };
    use crate::testkit::reports::{CalReport, Ds4Report, DsReport};

    // Right byte: Y 01 X 02 B 04 A 08 R 40 ZR 80 | shared: Minus 01 Plus 02 RStick 04 LStick 08
    // Home 10 Capture 20 | left: Down 01 Up 02 Right 04 Left 08 L 40 ZL 80
    const Y: u8 = 0x01;
    const X: u8 = 0x02;
    const B: u8 = 0x04;
    const A: u8 = 0x08;

    const FACE_BITS: [(&str, u8); 4] = [
        ("square", 0x10),
        ("cross", 0x20),
        ("circle", 0x40),
        ("triangle", 0x80),
    ];

    /// A report of `fmt` with the given buttons (the Python `BUILDERS[fmt](**kw)`).
    fn report(fmt: Format, b0: u8, b1: u8, b2: u8, bt: bool) -> Vec<u8> {
        match fmt {
            Format::DualSense => DsReport {
                b0,
                b1,
                b2,
                bt,
                ..Default::default()
            }
            .build(),
            Format::Ds4 => Ds4Report {
                b0,
                b1,
                b2,
                bt,
                ..Default::default()
            }
            .build(),
        }
    }

    fn buttons_for(fmt: Format, layout: Layout, b0: u8, b1: u8, b2: u8, bt: bool) -> [u8; 3] {
        let st = parse_report(fmt, &report(fmt, b0, b1, b2, bt)).expect("parses");
        map_buttons(&st, layout, 30)
    }

    // ----------------------------------------------------------------- buttons

    #[test]
    fn face_buttons_positional() {
        for fmt in [Format::DualSense, Format::Ds4] {
            for bt in [false, true] {
                for (name, sw) in [("cross", B), ("circle", A), ("square", Y), ("triangle", X)] {
                    let bit = FACE_BITS.iter().find(|(n, _)| *n == name).unwrap().1;
                    let got = buttons_for(fmt, Layout::Positional, 0x08 | bit, 0, 0, bt);
                    assert_eq!(got, [sw, 0, 0], "{fmt} bt={bt} {name}");
                }
            }
        }
    }

    #[test]
    fn face_buttons_label_layout() {
        for fmt in [Format::DualSense, Format::Ds4] {
            for (name, sw) in [("cross", A), ("circle", B), ("square", X), ("triangle", Y)] {
                let bit = FACE_BITS.iter().find(|(n, _)| *n == name).unwrap().1;
                let got = buttons_for(fmt, Layout::Label, 0x08 | bit, 0, 0, false);
                assert_eq!(got, [sw, 0, 0], "{fmt} {name}");
            }
        }
    }

    #[test]
    fn shoulders_system_and_stick_clicks() {
        for fmt in [Format::DualSense, Format::Ds4] {
            // L1 R1 Create Options L3 R3 | PS Touchpad
            let got = buttons_for(
                fmt,
                Layout::Positional,
                0x08,
                0x01 | 0x02 | 0x10 | 0x20 | 0x40 | 0x80,
                0x01 | 0x02,
                false,
            );
            let right = 0x40; // R
            let shared = 0x01 | 0x02 | 0x04 | 0x08 | 0x10 | 0x20; // Minus Plus RStick LStick Home Capture
            let left = 0x40; // L
            assert_eq!(got, [right, shared, left], "{fmt}");
        }
    }

    #[test]
    fn dpad_all_directions() {
        let expect = [
            (0, 0x02),
            (1, 0x02 | 0x04),
            (2, 0x04),
            (3, 0x04 | 0x01),
            (4, 0x01),
            (5, 0x01 | 0x08),
            (6, 0x08),
            (7, 0x08 | 0x02),
            (8, 0),
        ];
        for fmt in [Format::DualSense, Format::Ds4] {
            for (hat, bits) in expect {
                assert_eq!(
                    buttons_for(fmt, Layout::Positional, hat, 0, 0, false)[2],
                    bits,
                    "{fmt} {hat}"
                );
            }
        }
    }

    #[test]
    fn triggers_threshold() {
        for fmt in [Format::DualSense, Format::Ds4] {
            let bytes = match fmt {
                Format::DualSense => DsReport {
                    l2: 29,
                    r2: 30,
                    ..Default::default()
                }
                .build(),
                Format::Ds4 => Ds4Report {
                    l2: 29,
                    r2: 30,
                    ..Default::default()
                }
                .build(),
            };
            let st = parse_report(fmt, &bytes).unwrap();
            assert_eq!((st.l2, st.r2), (29, 30));
            assert_eq!(map_buttons(&st, Layout::Positional, 30), [0x80, 0, 0]); // ZR only
            assert_eq!(map_buttons(&st, Layout::Positional, 29), [0x80, 0, 0x80]); // ZL and ZR
            assert_eq!(map_buttons(&st, Layout::Positional, 200), [0, 0, 0]);
        }
    }

    #[test]
    fn mixed_state_has_no_cross_talk() {
        let r = DsReport {
            b0: 0x20 | 0x04,
            b1: 0x04,
            l2: 255,
            ..Default::default()
        }
        .build();
        let st = parse_dualsense(&r).unwrap(); // cross, hat S, L2
        assert_eq!(
            map_buttons(&st, Layout::Positional, 30),
            [B, 0, 0x01 | 0x80]
        ); // B | Down + ZL
    }

    // ------------------------------------------------------------------- sticks

    #[test]
    fn stick_center_and_extremes() {
        // The firmware's calibration: center 2048, +-0x700 to the edges.
        assert_eq!(stick_to_switch(128, 128, 0.0), (2048, 2048));
        assert_eq!(stick_to_switch(0, 128, 0.0), (2048 - 1792, 2048)); // left
        assert_eq!(stick_to_switch(255, 128, 0.0), (2048 + 1792, 2048)); // right
        assert_eq!(stick_to_switch(128, 0, 0.0), (2048, 2048 + 1792)); // PS up = 0 -> Switch up = larger
        assert_eq!(stick_to_switch(128, 255, 0.0), (2048, 2048 - 1792)); // down
    }

    #[test]
    fn stick_default_deadzone_is_zero() {
        // 1/127 of full deflection is passed through (the Switch applies its own deadzone)
        let one = (1792.0f64 / 127.0).round_ties_even() as i32;
        assert_eq!(stick_to_switch(129, 128, 0.0), (2048 + one, 2048));
        assert_eq!(Converter::with_defaults().deadzone, 0.0);
        assert_eq!(ConvSettings::default().deadzone, 0.0);
    }

    #[test]
    fn stick_deadzone() {
        assert_eq!(stick_to_switch(128 + 5, 128 - 5, 0.1), (2048, 2048));
        let (x, _) = stick_to_switch(255, 128, 0.1);
        assert_eq!(x, 2048 + 1792);
        let (x, _) = stick_to_switch(128 + 64, 128, 0.1);
        assert!(2048 < x && x < 3100);
        // diagonal at full deflection stays inside the 12-bit range, and inside +-1792
        let (sx, sy) = stick_to_switch(255, 0, 0.05);
        assert!((0..=4095).contains(&sx) && (0..=4095).contains(&sy));
        assert!(f64::from(sx - 2048).hypot(f64::from(sy - 2048)) <= 1792.5);
    }

    /// The formula of the Python test `reference_stick` (always with `hypot`).
    fn reference_stick(x: u8, y: u8, deadzone: f64) -> (i32, i32) {
        let (mut nx, mut ny) = (AXIS_F[usize::from(x)], -AXIS_F[usize::from(y)]);
        let mag = nx.hypot(ny);
        if mag <= deadzone {
            nx = 0.0;
            ny = 0.0;
        } else {
            let k = ((mag - deadzone) / (1.0 - deadzone)).min(1.0) / mag;
            nx *= k;
            ny *= k;
        }
        (to12(nx), to12(ny))
    }

    #[test]
    fn stick_lookup_table_matches_the_formula_everywhere() {
        for x in (0..=255u8).step_by(3) {
            for y in (0..=255u8).step_by(3) {
                assert_eq!(
                    stick_to_switch(x, y, 0.0),
                    reference_stick(x, y, 0.0),
                    "{x},{y}"
                );
            }
        }
        for (x, y) in [
            (0, 0),
            (255, 255),
            (255, 0),
            (0, 255),
            (128, 128),
            (127, 129),
            (255, 128),
        ] {
            assert_eq!(
                stick_to_switch(x, y, 0.0),
                reference_stick(x, y, 0.0),
                "{x},{y}"
            );
        }
    }

    #[test]
    fn axis_table_is_exact_at_the_anchor_points() {
        assert_eq!(AXIS_F[0], -1.0);
        assert_eq!(AXIS_F[128], 0.0);
        assert_eq!(AXIS_F[255], 1.0);
        assert_eq!(AXIS_F[127], -1.0 / 128.0);
    }

    #[test]
    fn s16_rounds_half_to_even_and_saturates() {
        assert_eq!(s16(0.5), 0);
        assert_eq!(s16(1.5), 2);
        assert_eq!(s16(2.5), 2);
        assert_eq!(s16(-0.5), 0);
        assert_eq!(s16(-1.5), -2);
        assert_eq!(s16(1e9), 32767);
        assert_eq!(s16(-1e9), -32768);
        assert_eq!(to12(0.0), 2048);
        assert_eq!(to12(2.0), 4095);
        assert_eq!(to12(-2.0), 0);
    }

    // --------------------------------------------------- IMU timing end to end

    /// Report i of a pad streaming every `step` s: gyro y rises 100 raw counts per report.
    fn ramp_state(i: u32, step: f64, ts: bool) -> PadState {
        PadState {
            gyro: [0, (100 * i) as i16, 0],
            accel: [0, 8192, 0],
            timestamp: ts.then(|| (f64::from(i) * step / DS_TS_UNIT).round_ties_even() as u32),
            ts_unit: DS_TS_UNIT,
            ts_wrap: DS_TS_WRAP,
            ..PadState::default()
        }
    }

    fn ramp(i: u32) -> PadState {
        ramp_state(i, 0.004, true)
    }

    fn imu_from(payload: &[u8; INPUT_LEN]) -> [Sample; 3] {
        let v = |k: usize| i16::from_le_bytes([payload[9 + 2 * k], payload[10 + 2 * k]]);
        std::array::from_fn(|s| std::array::from_fn(|c| v(6 * s + c)))
    }

    fn flat_cal() -> ImuCalibration {
        parse_calibration(&CalReport::default().build(), false)
    }

    #[test]
    fn converter_sends_the_window_ending_at_the_newest_sample() {
        let base = 10.0;
        let mut conv = Converter::with_defaults();
        for i in 0..20 {
            conv.update(&ramp(i), base + 0.004 * f64::from(i));
        }
        let expect = |t: f64, conv: &Converter| {
            conv.imu
                .convert([0, (100.0 * t / 0.004).round() as i16, 0], [0, 8192, 0])
        };
        let check = |payload: [u8; INPUT_LEN], times: [f64; 3], conv: &Converter| {
            let got = imu_from(&payload);
            for (sample, t) in got.iter().zip(times) {
                let want = expect(t, conv);
                assert!(
                    sample
                        .iter()
                        .zip(want)
                        .all(|(a, b)| (i32::from(*a) - i32::from(b)).abs() <= 2),
                    "{t}: {sample:?} vs {want:?}"
                );
            }
        };
        let p = conv.payload(base + 0.076);
        check(p, [0.066, 0.071, 0.076], &conv); // t-10, t-5, t: oldest first
        let p = conv.payload(base + 0.079);
        check(p, [0.066, 0.071, 0.076], &conv); // no new report: same window
        conv.update(&ramp(20), base + 0.080);
        let p = conv.payload(base + 0.080);
        check(p, [0.070, 0.075, 0.080], &conv); // anchored to the new report
                                                // the newest sample is exactly the newest report's value: zero IMU delay on the PC
        let p = conv.payload(base + 0.080);
        assert_eq!(
            imu_from(&p)[2],
            conv.imu.convert([0, 2000, 0], [0, 8192, 0])
        );
        // stall: all three samples hold the last accel, with gyro 0 (a held gyro keeps turning)
        let last = imu_from(&conv.payload(base + 2.0));
        assert_eq!(last, [last[0]; 3]);
        let held = expect(0.080, &conv);
        assert!(last[0][3..] == [0, 0, 0] && held[3..] != [0, 0, 0]);
        assert!(last[0][..3]
            .iter()
            .zip(&held[..3])
            .all(|(a, b)| (i32::from(*a) - i32::from(*b)).abs() <= 2));
    }

    #[test]
    fn converter_repeated_identical_reports_for_over_20ms_are_a_stall() {
        // The Omega receiver re-sends its last report byte for byte while the pad is off: same sensor
        // timestamp, same gyro, same accel, at the usual 250 Hz.
        let base = 10.0;
        let mut conv = Converter::with_defaults();
        for i in 0..20 {
            conv.update(&ramp(i), base + 0.004 * f64::from(i));
        }
        let fresh_at = base + 0.004 * 19.0;
        let live_accel: [i16; 3] = imu_from(&conv.payload(fresh_at))[2][..3]
            .try_into()
            .unwrap();
        for k in 1..40 {
            let t = fresh_at + 0.004 * f64::from(k);
            conv.update(&ramp(19), t);
            let got = imu_from(&conv.payload(t));
            if t - fresh_at <= 0.020 {
                // up to IMU_STALL: still the live window
                assert_ne!(got[2][3..], [0, 0, 0]);
            } else {
                assert!(got.iter().all(|s| s[3..] == [0, 0, 0]), "{k}");
                assert!(got.iter().all(|s| s[..3] == live_accel), "{k}");
            }
        }
        assert!(conv.clock.use_device && conv.clock.bad == 0); // repeats never reached ImuClock
                                                               // the pad comes back with a new timestamp: gyro is live again
        let back = fresh_at + 0.004 * 40.0;
        conv.update(&ramp(60), back);
        assert_ne!(imu_from(&conv.payload(back))[2][3..], [0, 0, 0]);
    }

    #[test]
    fn converter_repeats_dont_stall_a_pad_whose_timestamp_is_constant_but_whose_gyro_moves() {
        // An adapter with a garbage constant timestamp field: the values still change, so the reports
        // are real samples (ImuClock drops the timestamp and uses arrival time).
        let base = 10.0;
        let mut conv = Converter::with_defaults();
        for i in 0..60 {
            let mut st = ramp(i);
            st.timestamp = Some(12345);
            conv.update(&st, base + 0.004 * f64::from(i));
        }
        let got = imu_from(&conv.payload(base + 0.004 * 59.0));
        assert_ne!(got[2][3..], [0, 0, 0]);
        assert!(!conv.clock.use_device);
    }

    #[test]
    fn converter_reports_without_a_timestamp_are_never_dropped_as_repeats() {
        let mut conv = Converter::with_defaults();
        let st = ramp_state(5, 0.004, false);
        for k in 0..10 {
            conv.update(&st, 3.0 + 0.004 * f64::from(k)); // identical, but no timestamp to judge by
        }
        assert_ne!(imu_from(&conv.payload(3.0 + 0.036))[2][3..], [0, 0, 0]);
    }

    #[test]
    fn converter_without_pad_timestamps_uses_arrival_time() {
        let base = 10.0;
        let mut conv = Converter::with_defaults();
        for i in 0..20 {
            conv.update(&ramp_state(i, 0.004, false), base + 0.004 * f64::from(i));
        }
        let got = imu_from(&conv.payload(base + 0.076));
        // gyro y -> Switch Z (x cos), later samples are larger
        let gz: Vec<i32> = got.iter().map(|g| i32::from(g[5])).collect();
        assert!(gz[0] < gz[1] && gz[1] < gz[2]);
        assert!(((gz[1] - gz[0]) - (gz[2] - gz[1])).abs() <= 2);
    }

    #[test]
    fn converter_payload_end_to_end() {
        let cal = flat_cal();
        let mut conv = Converter::new(&cal, Layout::Positional, 0.0, 30);
        let r = DsReport {
            lx: 0,
            ly: 128,
            rx: 128,
            ry: 0,
            b0: 0x08 | 0x20,
            b1: 0x02,
            accel: [0, 8192, 0],
            ..Default::default()
        }
        .build();
        conv.update(&parse_dualsense(&r).unwrap(), 1.0);
        let p = conv.payload(1.0);
        assert_eq!(p.len(), 45);
        assert_eq!(p[0..3], [B | 0x40, 0, 0]);
        assert_eq!(p[3..6], [0x00, 0x01, 0x80]); // x=256 (left, full), y=2048
        assert_eq!(p[6..9], [0x00, 0x08, 0xF0]); // x=2048, y=3840 (up, full)
                                                 // one sample so far: held for all three; flat pad reads (-688, 0, 4038)
        assert_eq!(imu_from(&p), [NEUTRAL_IMU; 3]);
    }

    #[test]
    fn converter_keepalive_payload_equals_the_one_just_sent() {
        let mut conv = Converter::with_defaults();
        let r = DsReport {
            lx: 10,
            b0: 0x08 | 0x20,
            accel: [0, 8192, 0],
            ..Default::default()
        }
        .build();
        conv.update(&parse_dualsense(&r).unwrap(), 1.0);
        let first = conv.payload(1.0);
        assert_eq!(conv.payload(1.004), first); // quiet pad: identical resend
        let mut want = Vec::new();
        want.extend([0u8; 3]);
        want.extend([0x00, 0x08, 0x80, 0x00, 0x08, 0x80]);
        for v in NEUTRAL_IMU.iter().cycle().take(18) {
            want.extend(v.to_le_bytes());
        }
        assert_eq!(Converter::with_defaults().payload(0.0).to_vec(), want);
    }

    #[test]
    fn converter_has_state_only_after_a_report_and_follows_live_settings() {
        let mut conv = Converter::with_defaults();
        assert!(!conv.has_state());
        let _ = conv.payload(0.0); // a neutral payload does not count as state
        assert!(!conv.has_state());
        let r = DsReport {
            b0: 0x08 | 0x20,
            ..Default::default()
        }
        .build();
        conv.update(&parse_dualsense(&r).unwrap(), 1.0);
        assert!(conv.has_state());
        assert_eq!(conv.head()[0], B);
        conv.set_settings(&ConvSettings {
            layout: Layout::Label,
            ..ConvSettings::default()
        });
        assert_eq!(conv.head()[0], A); // the head follows without a new report
        conv.set_settings(&ConvSettings {
            trigger_threshold: 0,
            ..ConvSettings::default()
        });
        assert_eq!(conv.head()[0], B | 0x80); // threshold 0: R2 = 0 counts as ZR
        assert!(!conv.stalled(1.0) && conv.stalled(1.1));
    }

    // ------------------------------------------- tilt constants and numerics

    #[test]
    fn tilt_constants_match_this_platforms_libm() {
        // The constants come from Python's bits; the CI platform's libm must agree, else the golden
        // traces would drift (design section 5.2).
        let t = crate::imu::TILT_DEG.to_radians();
        assert_eq!(t.sin().to_bits(), SIN_T.to_bits());
        assert_eq!(t.cos().to_bits(), COS_T.to_bits());
    }

    #[test]
    fn timestamp_units_are_python_s() {
        assert_eq!(DS_TS_UNIT.to_bits(), (1e-6f64 / 3.0).to_bits());
        assert_eq!(
            crate::parse::DS4_TS_UNIT.to_bits(),
            (16e-6f64 / 3.0).to_bits()
        );
    }
}
