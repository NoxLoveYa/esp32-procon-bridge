//! Touchpad joystick mode (design sections 6.2-6.4): the pad's touchpad drives a stick of the user's
//! choice, mapped relatively. Finger velocity becomes stick deflection:
//!
//! ```text
//! finger velocity -> smoothing -> deadzone -> curve -> max deflection -> combine with the physical stick
//! ```
//!
//! [`TouchCfg`] is the user's setting (it is also the `mapping.touchpad` JSON of the settings file, with
//! the strict check [`TouchCfg::validate`] and the lenient fix [`TouchCfg::sanitize`]). [`TouchStick`] is
//! the state machine the converter feeds one pad report at a time.
//!
//! Hot-path rules: no allocation, no I/O, no clock reads. Time is an argument, so the tests drive it with
//! a virtual clock. The pad's own sensor timestamp, not the arrival time, spaces the samples whenever the
//! report has one: Windows delivers HID reports with about +-1 ms of jitter at 250 Hz, which would be
//! +-25 % of speed noise.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::parse::{PadState, TouchPoint};

/// Pad units per pad width: one scale for both axes keeps diagonals undistorted (both pads are 1920 wide).
pub const W: f64 = 1920.0;
/// Pad widths per second that give full deflection at sensitivity 1, linear curve, no deadzone.
pub const V_REF: f64 = 1.5;
/// Smallest and largest step the velocity maths uses (seconds); a step outside is clamped.
pub const DT_MIN: f64 = 0.0005;
pub const DT_MAX: f64 = 0.05;
/// A gap between two samples longer than this (seconds) re-anchors the finger: no velocity across it.
pub const REANCHOR: f64 = 0.1;
/// No report for this long (seconds) and the output reads 0 (the pad is gone or silent).
pub const STALE: f64 = 0.1;
/// A decaying output below this magnitude snaps to 0.
pub const SNAP: f64 = 0.002;

/// Most points of a custom curve.
pub const MAX_CURVE_POINTS: usize = 8;

// ------------------------------------------------------------------------------------------ settings

/// What the touchpad does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TouchMode {
    /// The click is Capture and nothing else is read from the pad (today's behaviour, byte-identical).
    #[default]
    Default,
    /// The touchpad drives a stick.
    Joystick,
}

/// Which Switch stick the touchpad drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetStick {
    Left,
    #[default]
    Right,
}

/// How the touch contribution joins the physical stick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Combine {
    /// Vector sum, scaled back to the unit circle when longer than 1.
    #[default]
    Add,
    /// The longer of the two vectors, whole (no axis mixing).
    Max,
}

/// What pressing the touchpad does in joystick mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClickMode {
    /// Capture, as in default mode.
    #[default]
    Capture,
    /// A press of the target stick (L3 or R3).
    Stick,
    /// Nothing.
    None,
}

/// The points of a custom curve: up to [`MAX_CURVE_POINTS`] `(x, y)` pairs, `Copy` so settings stay
/// `Copy`. In JSON it is an array of `[x, y]` pairs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CustomPoints {
    pts: [(f32, f32); MAX_CURVE_POINTS],
    len: u8,
}

impl CustomPoints {
    /// The identity line `[[0, 0], [1, 1]]`.
    pub const LINEAR: CustomPoints = {
        let mut pts = [(0.0, 0.0); MAX_CURVE_POINTS];
        pts[1] = (1.0, 1.0);
        CustomPoints { pts, len: 2 }
    };

    /// `None` when there are more than [`MAX_CURVE_POINTS`].
    pub fn new(points: &[(f32, f32)]) -> Option<CustomPoints> {
        if points.len() > MAX_CURVE_POINTS {
            return None;
        }
        let mut pts = [(0.0, 0.0); MAX_CURVE_POINTS];
        pts[..points.len()].copy_from_slice(points);
        Some(CustomPoints {
            pts,
            len: points.len() as u8,
        })
    }

    pub fn as_slice(&self) -> &[(f32, f32)] {
        &self.pts[..usize::from(self.len)]
    }
}

impl Default for CustomPoints {
    fn default() -> Self {
        CustomPoints::LINEAR
    }
}

impl Serialize for CustomPoints {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.as_slice().iter().map(|(x, y)| [*x, *y]))
    }
}

impl<'de> Deserialize<'de> for CustomPoints {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Vec::<[f32; 2]>::deserialize(d)?;
        if v.len() > MAX_CURVE_POINTS {
            return Err(D::Error::custom(format!(
                "custom needs 2..{MAX_CURVE_POINTS} points, got {}",
                v.len()
            )));
        }
        let pts: Vec<(f32, f32)> = v.iter().map(|p| (p[0], p[1])).collect();
        CustomPoints::new(&pts).ok_or_else(|| D::Error::custom("too many points"))
    }
}

/// Default exponent of the `power` curve.
pub const DEFAULT_EXPONENT: f64 = 1.5;
/// Default steepness of the `s_curve` curve.
pub const DEFAULT_STEEPNESS: f64 = 2.0;

fn default_exponent() -> f64 {
    DEFAULT_EXPONENT
}

fn default_steepness() -> f64 {
    DEFAULT_STEEPNESS
}

/// The response curve `[0, 1] -> [0, 1]` applied to the normalised speed `m`. JSON: an object tagged by
/// `kind`: `{"kind":"power","exponent":1.5}`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Curve {
    /// `c = m`.
    Linear,
    /// `c = m^exponent`, exponent 0.2..=5.
    Power {
        #[serde(default = "default_exponent")]
        exponent: f64,
    },
    /// `c = m^k / (m^k + (1-m)^k)`, steepness k 1..=6; exact at 0, 0.5 and 1.
    SCurve {
        #[serde(default = "default_steepness")]
        steepness: f64,
    },
    /// Piecewise linear through 2..=8 points.
    Custom {
        #[serde(default)]
        points: CustomPoints,
    },
}

impl Default for Curve {
    fn default() -> Self {
        Curve::Power {
            exponent: DEFAULT_EXPONENT,
        }
    }
}

impl Curve {
    /// Strict check; the sentence names the problem (the caller adds the `touchpad.curve: ` prefix).
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Curve::Linear => Ok(()),
            Curve::Power { exponent } => {
                if in_range(*exponent, 0.2, 5.0) {
                    Ok(())
                } else {
                    Err(format!(
                        "power exponent must be 0.2..5, got {}",
                        shown(*exponent)
                    ))
                }
            }
            Curve::SCurve { steepness } => {
                if in_range(*steepness, 1.0, 6.0) {
                    Ok(())
                } else {
                    Err(format!(
                        "s_curve steepness must be 1..6, got {}",
                        shown(*steepness)
                    ))
                }
            }
            Curve::Custom { points } => {
                let p = points.as_slice();
                if p.iter().any(|(x, y)| !x.is_finite() || !y.is_finite()) {
                    return Err("custom points must be finite numbers".to_owned());
                }
                if p.iter().any(|(_, y)| !(0.0..=1.0).contains(y))
                    || p.iter().any(|(x, _)| !(0.0..=1.0).contains(x))
                {
                    return Err("custom points must be inside 0..1".to_owned());
                }
                if !(2..=MAX_CURVE_POINTS).contains(&p.len()) {
                    return Err(format!(
                        "custom needs 2..{MAX_CURVE_POINTS} points, got {}",
                        p.len()
                    ));
                }
                if p[0].0 != 0.0 || p[p.len() - 1].0 != 1.0 {
                    return Err("custom points must start at x=0 and end at x=1".to_owned());
                }
                if p.windows(2).any(|w| w[1].0 <= w[0].0) {
                    return Err("custom point x values must strictly increase".to_owned());
                }
                if p.windows(2).any(|w| w[1].1 < w[0].1) {
                    return Err("custom point y values must not decrease".to_owned());
                }
                Ok(())
            }
        }
    }
}

/// `curve(c, m)`: the response at normalised speed `m` (clamped to 0..1). The result is in 0..1. A curve
/// that fails [`Curve::validate`] still evaluates to something finite in 0..1.
pub fn curve(c: &Curve, m: f64) -> f64 {
    let m = if m.is_nan() { 0.0 } else { m.clamp(0.0, 1.0) };
    let v = match c {
        Curve::Linear => m,
        Curve::Power { exponent } => {
            if m <= 0.0 {
                0.0
            } else {
                m.powf(*exponent)
            }
        }
        Curve::SCurve { steepness } => {
            if m <= 0.0 {
                0.0
            } else if m >= 1.0 {
                1.0
            } else {
                let a = m.powf(*steepness);
                let b = (1.0 - m).powf(*steepness);
                a / (a + b)
            }
        }
        Curve::Custom { points } => interpolate(points.as_slice(), m),
    };
    if v.is_nan() {
        0.0
    } else {
        v.clamp(0.0, 1.0)
    }
}

fn interpolate(p: &[(f32, f32)], m: f64) -> f64 {
    let Some(first) = p.first() else {
        return m;
    };
    if m <= f64::from(first.0) {
        return f64::from(first.1);
    }
    for w in p.windows(2) {
        let (x0, y0) = (f64::from(w[0].0), f64::from(w[0].1));
        let (x1, y1) = (f64::from(w[1].0), f64::from(w[1].1));
        if m <= x1 {
            let dx = x1 - x0;
            return if dx <= 0.0 {
                y1
            } else {
                y0 + (y1 - y0) * (m - x0) / dx
            };
        }
    }
    p.last().map_or(m, |l| f64::from(l.1))
}

/// The touchpad settings: `mapping.touchpad` in `settings.json` (design section 6.4), and what
/// `ConvSettings` hands to the input thread (`Copy`: no allocation on the hot path).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TouchCfg {
    pub mode: TouchMode,
    pub stick: TargetStick,
    /// 0.1..=10.
    pub sensitivity: f64,
    /// 0..=0.5, on the normalised speed, before the curve.
    pub deadzone: f64,
    /// 0.1..=1.
    pub max_deflection: f64,
    /// Time constant of the velocity smoothing, 0..=200 ms.
    pub smoothing_ms: u16,
    /// Time constant of the return to center when the finger lifts, 0..=1000 ms (0 = at once).
    pub release_ms: u16,
    pub combine: Combine,
    pub invert_y: bool,
    pub click: ClickMode,
    pub curve: Curve,
}

impl Default for TouchCfg {
    fn default() -> Self {
        TouchCfg {
            mode: TouchMode::Default,
            stick: TargetStick::Right,
            sensitivity: 1.0,
            deadzone: 0.05,
            max_deflection: 1.0,
            smoothing_ms: 20,
            release_ms: 40,
            combine: Combine::Add,
            invert_y: false,
            click: ClickMode::Capture,
            curve: Curve::default(),
        }
    }
}

fn in_range(v: f64, lo: f64, hi: f64) -> bool {
    v.is_finite() && (lo..=hi).contains(&v)
}

/// A number for a message: `NaN` and `inf` as words, others as Rust prints them (`12`, `0.07`).
fn shown(v: f64) -> String {
    format!("{v}")
}

impl TouchCfg {
    /// Strict check of a change coming from the UI: the first problem as one sentence, for example
    /// `touchpad.sensitivity must be 0.1..10, got 12`. Non-finite numbers are refused.
    pub fn validate(&self) -> Result<(), String> {
        let float = |name: &str, v: f64, lo: f64, hi: f64, range: &str| {
            if in_range(v, lo, hi) {
                Ok(())
            } else {
                Err(format!("touchpad.{name} must be {range}, got {}", shown(v)))
            }
        };
        float("sensitivity", self.sensitivity, 0.1, 10.0, "0.1..10")?;
        float("deadzone", self.deadzone, 0.0, 0.5, "0..0.5")?;
        float("max_deflection", self.max_deflection, 0.1, 1.0, "0.1..1")?;
        if self.smoothing_ms > 200 {
            return Err(format!(
                "touchpad.smoothing_ms must be 0..200, got {}",
                self.smoothing_ms
            ));
        }
        if self.release_ms > 1000 {
            return Err(format!(
                "touchpad.release_ms must be 0..1000, got {}",
                self.release_ms
            ));
        }
        self.curve
            .validate()
            .map_err(|e| format!("touchpad.curve: {e}"))
    }

    /// Fix whatever [`validate`](Self::validate) refuses, the way loading a file does: each bad field
    /// goes back to its default (a bad curve to the default curve). One warning per fix, with the path
    /// `mapping.touchpad.<field>`.
    pub fn sanitize(&mut self, warn: &mut Vec<String>) {
        let d = TouchCfg::default();
        let mut float = |name: &str, v: &mut f64, lo: f64, hi: f64, range: &str, default: f64| {
            if !in_range(*v, lo, hi) {
                warn.push(format!(
                    "mapping.touchpad.{name} {} is outside {range}; using {default}",
                    shown(*v)
                ));
                *v = default;
            }
        };
        float(
            "sensitivity",
            &mut self.sensitivity,
            0.1,
            10.0,
            "0.1..10",
            d.sensitivity,
        );
        float(
            "deadzone",
            &mut self.deadzone,
            0.0,
            0.5,
            "0..0.5",
            d.deadzone,
        );
        float(
            "max_deflection",
            &mut self.max_deflection,
            0.1,
            1.0,
            "0.1..1",
            d.max_deflection,
        );
        if self.smoothing_ms > 200 {
            warn.push(format!(
                "mapping.touchpad.smoothing_ms {} is outside 0..200; using {}",
                self.smoothing_ms, d.smoothing_ms
            ));
            self.smoothing_ms = d.smoothing_ms;
        }
        if self.release_ms > 1000 {
            warn.push(format!(
                "mapping.touchpad.release_ms {} is outside 0..1000; using {}",
                self.release_ms, d.release_ms
            ));
            self.release_ms = d.release_ms;
        }
        if let Err(e) = self.curve.validate() {
            warn.push(format!(
                "mapping.touchpad.curve: {e}; using the default curve"
            ));
            self.curve = d.curve;
        }
    }
}

// ------------------------------------------------------------------------------------- live values

/// What the live preview shows of the touch contribution (design section 6.3): the stick vector the
/// touchpad adds, and the operating point on the curve.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct TouchLive {
    /// The touch contribution to the target stick, -1..1 each axis, up = +y (before combining).
    pub out: [f32; 2],
    /// Normalised speed after sensitivity and deadzone, 0..1 (the curve's input).
    pub m: f32,
    /// The curve's output at `m`, 0..1.
    pub c: f32,
    /// The smoothed finger speed in pad widths per second.
    pub speed: f32,
}

// ------------------------------------------------------------------------------------------- clock

/// Turns report arrivals and the pad's sensor timestamp into a running time in seconds. With a usable
/// timestamp the step is the tick delta (with wrap) times the tick length; without one, or when the
/// timestamp did not move (the Omega receiver repeats its last report), the step is the arrival gap. A
/// gap longer than half the counter period aliases the tick delta, so it also falls back to arrival.
#[derive(Debug, Clone, Copy)]
struct TouchClock {
    last_ticks: Option<u32>,
    last_arrival: Option<f64>,
    t: f64,
}

impl TouchClock {
    const fn new() -> TouchClock {
        TouchClock {
            last_ticks: None,
            last_arrival: None,
            t: 0.0,
        }
    }

    fn stamp(&mut self, arrival: f64, s: &PadState) -> f64 {
        let Some(last_arrival) = self.last_arrival else {
            self.last_arrival = Some(arrival);
            self.last_ticks = s.timestamp;
            self.t = arrival;
            return self.t;
        };
        let gap = (arrival - last_arrival).max(0.0);
        let usable = s.ts_unit > 0.0 && s.ts_wrap > 0;
        let dt = match (s.timestamp, self.last_ticks) {
            (Some(ticks), Some(last)) if usable && gap < s.ts_wrap as f64 * s.ts_unit / 2.0 => {
                let delta = (i64::from(ticks) - i64::from(last)).rem_euclid(s.ts_wrap as i64);
                if delta == 0 {
                    gap
                } else {
                    delta as f64 * s.ts_unit
                }
            }
            _ => gap,
        };
        self.last_arrival = Some(arrival);
        self.last_ticks = s.timestamp;
        self.t += dt;
        self.t
    }
}

// ---------------------------------------------------------------------------------------- the stick

/// The finger the velocity is measured on.
#[derive(Debug, Clone, Copy)]
struct Anchor {
    id: u8,
    x: u16,
    y: u16,
}

/// The touchpad-as-stick state machine. One per pad; [`TouchStick::feed`] takes a report,
/// [`TouchStick::output`] reads the result (with the stale guard).
#[derive(Debug, Clone, Copy)]
pub struct TouchStick {
    clock: TouchClock,
    tracked_id: Option<u8>,
    /// The finger of the previous sample (`None` after a lift or before the first sample).
    last: Option<Anchor>,
    /// Time of the previous sample.
    t_prev: Option<f64>,
    /// Smoothed finger velocity in pad widths per second (x right, y down, like the pad).
    v_s: [f64; 2],
    out: [f64; 2],
    /// Arrival time of the newest report (for the stale guard).
    t_last: Option<f64>,
    m: f64,
    c: f64,
    speed: f64,
}

impl Default for TouchStick {
    fn default() -> Self {
        TouchStick::new()
    }
}

impl TouchStick {
    pub const fn new() -> TouchStick {
        TouchStick {
            clock: TouchClock::new(),
            tracked_id: None,
            last: None,
            t_prev: None,
            v_s: [0.0; 2],
            out: [0.0; 2],
            t_last: None,
            m: 0.0,
            c: 0.0,
            speed: 0.0,
        }
    }

    /// Forget everything (the mode was switched off or on).
    pub fn reset(&mut self) {
        *self = TouchStick::new();
    }

    /// Feed one pad report that arrived at `arrival` (seconds): stamp it with the pad's clock, run
    /// [`update`](Self::update), and note the arrival for the stale guard. Returns the new output.
    pub fn feed(&mut self, arrival: f64, pad: &PadState, cfg: &TouchCfg) -> [f64; 2] {
        if self.t_last.is_some_and(|t| arrival - t > STALE) {
            // The stream stopped for a while: whatever was left of the old motion is gone.
            self.v_s = [0.0; 2];
            self.out = [0.0; 2];
        }
        let t = self.clock.stamp(arrival, pad);
        let out = self.update(t, &pad.touch, pad.touch_valid, cfg);
        self.t_last = Some(arrival);
        out
    }

    /// One touch sample at time `t` (seconds, any steady base). `valid` false (a DualShock 4 report
    /// without a touch report) is no sample: the previous output is held.
    pub fn update(
        &mut self,
        t: f64,
        points: &[TouchPoint; 2],
        valid: bool,
        cfg: &TouchCfg,
    ) -> [f64; 2] {
        if !valid {
            return self.out;
        }
        let dt_raw = self.t_prev.map_or(0.0, |p| t - p);
        let dt = dt_raw.clamp(DT_MIN, DT_MAX);
        self.t_prev = Some(t);

        let primary = self.pick(points);
        let moving = match (primary, self.last) {
            (Some(p), Some(l)) => l.id == p.id && (0.0..=REANCHOR).contains(&dt_raw),
            _ => false,
        };
        self.tracked_id = primary.map(|p| p.id);

        if let (true, Some(p), Some(l)) = (moving, primary, self.last) {
            let v_raw = [
                (f64::from(p.x) - f64::from(l.x)) / W / dt,
                (f64::from(p.y) - f64::from(l.y)) / W / dt,
            ];
            let a = if cfg.smoothing_ms == 0 {
                1.0
            } else {
                1.0 - (-dt / (f64::from(cfg.smoothing_ms) / 1000.0)).exp()
            };
            self.v_s[0] += a * (v_raw[0] - self.v_s[0]);
            self.v_s[1] += a * (v_raw[1] - self.v_s[1]);
        } else {
            // Landing, a new finger, or a lift: no velocity to measure.
            self.v_s = [0.0; 2];
        }
        self.last = primary;

        if primary.is_some() {
            let s = self.v_s[0].hypot(self.v_s[1]);
            let n = s * cfg.sensitivity / V_REF;
            let m = if n <= cfg.deadzone {
                0.0
            } else {
                ((n - cfg.deadzone) / (1.0 - cfg.deadzone)).min(1.0)
            };
            let c = curve(&cfg.curve, m);
            let mag = c * cfg.max_deflection;
            let flip = if cfg.invert_y { -1.0 } else { 1.0 };
            self.out = if s > 0.0 {
                [
                    mag * self.v_s[0] / s + 0.0,
                    -(self.v_s[1] / s) * flip * mag + 0.0,
                ]
            } else {
                [0.0; 2]
            };
            (self.m, self.c, self.speed) = (m, c, s);
        } else {
            self.out = if cfg.release_ms == 0 {
                [0.0; 2]
            } else {
                let k = (-dt / (f64::from(cfg.release_ms) / 1000.0)).exp();
                let o = [self.out[0] * k, self.out[1] * k];
                if o[0].hypot(o[1]) < SNAP {
                    [0.0; 2]
                } else {
                    o
                }
            };
            (self.m, self.c, self.speed) = (0.0, 0.0, 0.0);
        }
        self.out
    }

    /// The finger to follow: the tracked id if it is still down, else the first finger that is down
    /// (which becomes the new anchor).
    fn pick(&self, points: &[TouchPoint; 2]) -> Option<Anchor> {
        let tracked = self
            .tracked_id
            .and_then(|id| points.iter().find(|p| p.active && p.id == id));
        tracked
            .or_else(|| points.iter().find(|p| p.active))
            .map(|p| Anchor {
                id: p.id,
                x: p.x,
                y: p.y,
            })
    }

    /// The stick contribution at `now` (seconds, the arrival clock of [`feed`](Self::feed)): 0 when no
    /// report came for [`STALE`] seconds. Up = +y.
    pub fn output(&self, now: f64) -> [f64; 2] {
        if self.is_stale(now) {
            [0.0; 2]
        } else {
            self.out
        }
    }

    /// The values for the live preview at `now`.
    pub fn live(&self, now: f64) -> TouchLive {
        if self.is_stale(now) {
            return TouchLive::default();
        }
        TouchLive {
            out: [self.out[0] as f32, self.out[1] as f32],
            m: self.m as f32,
            c: self.c as f32,
            speed: self.speed as f32,
        }
    }

    fn is_stale(&self, now: f64) -> bool {
        self.t_last.is_some_and(|t| now - t > STALE)
    }
}

/// Join the touch contribution `out` to the physical stick vector `phys` (both up = +y, unit circle).
/// With nothing to add, the physical vector comes back untouched (bit for bit).
pub fn combine(phys: [f64; 2], out: [f64; 2], how: Combine) -> [f64; 2] {
    if out == [0.0, 0.0] {
        return phys;
    }
    match how {
        Combine::Add => {
            let v = [phys[0] + out[0], phys[1] + out[1]];
            let len = v[0].hypot(v[1]);
            if len > 1.0 {
                [v[0] / len, v[1] / len]
            } else {
                v
            }
        }
        Combine::Max => {
            let sq = |v: [f64; 2]| v[0] * v[0] + v[1] * v[1];
            if sq(out) > sq(phys) {
                out
            } else {
                phys
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_design_defaults() {
        let d = TouchCfg::default();
        assert_eq!(d.mode, TouchMode::Default);
        assert_eq!(d.stick, TargetStick::Right);
        assert_eq!(
            (d.sensitivity, d.deadzone, d.max_deflection),
            (1.0, 0.05, 1.0)
        );
        assert_eq!((d.smoothing_ms, d.release_ms), (20, 40));
        assert_eq!(
            (d.combine, d.invert_y, d.click),
            (Combine::Add, false, ClickMode::Capture)
        );
        assert_eq!(d.curve, Curve::Power { exponent: 1.5 });
        assert!(d.validate().is_ok());
    }

    #[test]
    fn touch_curve_json_is_tagged_by_kind() {
        let cases = [
            (Curve::Linear, r#"{"kind":"linear"}"#),
            (
                Curve::Power { exponent: 2.0 },
                r#"{"kind":"power","exponent":2.0}"#,
            ),
            (
                Curve::SCurve { steepness: 3.0 },
                r#"{"kind":"s_curve","steepness":3.0}"#,
            ),
            (
                Curve::Custom {
                    points: CustomPoints::new(&[(0.0, 0.0), (0.5, 0.25), (1.0, 1.0)]).unwrap(),
                },
                r#"{"kind":"custom","points":[[0.0,0.0],[0.5,0.25],[1.0,1.0]]}"#,
            ),
        ];
        for (c, text) in cases {
            assert_eq!(serde_json::to_string(&c).unwrap(), text);
            assert_eq!(serde_json::from_str::<Curve>(text).unwrap(), c);
        }
        // a kind without its parameter takes the default
        assert_eq!(
            serde_json::from_str::<Curve>(r#"{"kind":"power"}"#).unwrap(),
            Curve::Power { exponent: 1.5 }
        );
        assert_eq!(
            serde_json::from_str::<Curve>(r#"{"kind":"s_curve"}"#).unwrap(),
            Curve::SCurve { steepness: 2.0 }
        );
        assert!(serde_json::from_str::<Curve>(r#"{"kind":"bezier"}"#).is_err());
        let nine = format!(
            r#"{{"kind":"custom","points":[{}]}}"#,
            ["[0,0]"; 9].join(",")
        );
        assert!(serde_json::from_str::<Curve>(&nine).is_err());
    }

    #[test]
    fn touch_combine_without_a_touch_returns_the_physical_vector_exactly() {
        let phys = [0.123_456_789_012_345_6, -0.987_654_321_098_765_4];
        for how in [Combine::Add, Combine::Max] {
            assert_eq!(combine(phys, [0.0, 0.0], how), phys);
        }
    }
}
