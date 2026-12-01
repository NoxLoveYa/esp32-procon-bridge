//! Touchpad joystick mode (design sections 6.2 and 6.6), driven on a virtual clock: nothing here reads
//! the wall clock, every report is stamped by the test. Test names start with `touch_` so
//! `cargo test -p bridge-core touch` lists them.
//!
//! The curve fixture for the front end lives at the bottom: `touch_curve_fixture_is_current` fails when
//! `app/src/ui/touch_curve.fixture.json` differs from what Rust computes now, and
//! `cargo test -p bridge-core --test touch -- --ignored --exact write_curve_fixture` rewrites it.

use bridge_core::convert::{map_buttons, stick_to_switch, Converter, Layout};
use bridge_core::parse::{
    parse_ds4, parse_dualsense, PadState, TouchPoint, DS4_TS_UNIT, DS4_TS_WRAP, DS_TS_UNIT,
    DS_TS_WRAP,
};
use bridge_core::testkit::reports::NO_TOUCH;
use bridge_core::testkit::{Ds4Report, DsReport};
use bridge_core::touch::{
    combine, curve, ClickMode, Combine, Curve, CustomPoints, TargetStick, TouchCfg, TouchMode,
    TouchStick, DT_MAX, REANCHOR, SNAP, STALE, V_REF, W,
};
use bridge_core::ConvSettings;
use proptest::prelude::*;

// ------------------------------------------------------------------------------------------ helpers

fn finger(id: u8, x: u16, y: u16) -> TouchPoint {
    TouchPoint {
        active: true,
        id,
        x,
        y,
    }
}

/// A report with these two points and no sensor timestamp (so the arrival time is the time).
fn pad(p0: Option<TouchPoint>, p1: Option<TouchPoint>) -> PadState {
    let off = TouchPoint {
        active: false,
        id: 0,
        x: 0,
        y: 0,
    };
    PadState {
        touch: [p0.unwrap_or(off), p1.unwrap_or(off)],
        touch_valid: true,
        ..PadState::default()
    }
}

/// Linear curve, no deadzone, no smoothing, no release: the output is the finger speed over `V_REF`.
fn plain() -> TouchCfg {
    TouchCfg {
        mode: TouchMode::Joystick,
        deadzone: 0.0,
        smoothing_ms: 0,
        release_ms: 0,
        curve: Curve::Linear,
        ..TouchCfg::default()
    }
}

fn mag(v: [f64; 2]) -> f64 {
    v[0].hypot(v[1])
}

/// A stick, a config and the virtual time; `step` moves the clock then feeds one report.
struct Rig {
    stick: TouchStick,
    cfg: TouchCfg,
    now: f64,
}

impl Rig {
    fn new(cfg: TouchCfg) -> Rig {
        Rig {
            stick: TouchStick::new(),
            cfg,
            now: 100.0,
        }
    }

    fn step(&mut self, dt: f64, p0: Option<TouchPoint>, p1: Option<TouchPoint>) -> [f64; 2] {
        self.now += dt;
        self.stick.feed(self.now, &pad(p0, p1), &self.cfg)
    }
}

/// 1/180 s per report and 16 pad units per report: exactly 1.5 pad widths per second.
const DT_180: f64 = 1.0 / 180.0;

/// `n` reports of a finger moving right at 1.5 widths per second; returns the last output.
fn swipe_right(rig: &mut Rig, n: usize, x0: u16) -> [f64; 2] {
    let mut out = [0.0; 2];
    for i in 0..n {
        out = rig.step(DT_180, Some(finger(1, x0 + 16 * i as u16, 500)), None);
    }
    out
}

// ------------------------------------------------------------------------------------ the maths

#[test]
fn touch_landing_gives_no_jump() {
    let mut rig = Rig::new(plain());
    assert_eq!(
        rig.step(DT_180, Some(finger(1, 900, 500)), None),
        [0.0, 0.0]
    );
    // the finger rests: still nothing
    for _ in 0..10 {
        assert_eq!(
            rig.step(DT_180, Some(finger(1, 900, 500)), None),
            [0.0, 0.0]
        );
    }
    // lands again far away after a lift in the middle of a fast swipe: the landing sample is silent
    let mut rig = Rig::new(plain());
    assert!(mag(swipe_right(&mut rig, 20, 100)) > 0.9);
    rig.step(DT_180, None, None);
    assert_eq!(
        rig.step(DT_180, Some(finger(2, 1700, 900)), None),
        [0.0, 0.0]
    );
}

#[test]
fn touch_constant_swipe_of_one_and_a_half_widths_per_second_is_full_deflection() {
    let mut rig = Rig::new(plain());
    let out = swipe_right(&mut rig, 40, 100);
    assert!((mag(out) - 1.0).abs() < 1e-9, "{out:?}");
    assert!(
        (out[0] - 1.0).abs() < 1e-9 && out[1].abs() < 1e-9,
        "{out:?}"
    );
    // sensitivity scales it
    let mut cfg = plain();
    cfg.sensitivity = 0.5;
    let mut rig = Rig::new(cfg);
    let out = swipe_right(&mut rig, 40, 100);
    assert!((mag(out) - 0.5).abs() < 1e-9, "{out:?}");
    // the speed constants are what the design says
    assert_eq!((W, V_REF), (1920.0, 1.5));
}

#[test]
fn touch_direction_up_is_positive_y_and_invert_y_flips_it() {
    // Finger moving up the pad (y shrinks) pushes the stick up (+y); right is +x.
    let up = |cfg: TouchCfg| {
        let mut rig = Rig::new(cfg);
        let mut out = [0.0; 2];
        for i in 0..30u16 {
            out = rig.step(DT_180, Some(finger(1, 960, 900 - 16 * i)), None);
        }
        out
    };
    let out = up(plain());
    assert!(out[1] > 0.99 && out[0].abs() < 1e-9, "{out:?}");
    let mut cfg = plain();
    cfg.invert_y = true;
    let out = up(cfg);
    assert!(out[1] < -0.99 && out[0].abs() < 1e-9, "{out:?}");
    // moving down and left
    let mut rig = Rig::new(plain());
    let mut out = [0.0; 2];
    for i in 0..30u16 {
        out = rig.step(DT_180, Some(finger(1, 1500 - 16 * i, 100 + 16 * i)), None);
    }
    assert!(out[0] < 0.0 && out[1] < 0.0, "{out:?}");
    assert!(
        (out[0] - out[1]).abs() < 1e-9,
        "a diagonal stays a diagonal: {out:?}"
    );
}

#[test]
fn touch_deadzone_boundary() {
    // 6 pad units per 10 ms = 0.3125 widths per second: n = 0.3125 * sensitivity / 1.5
    let run = |sens: f64, deadzone: f64| {
        let mut cfg = plain();
        cfg.sensitivity = sens;
        cfg.deadzone = deadzone;
        let mut rig = Rig::new(cfg);
        let mut out = [0.0; 2];
        for i in 0..8u16 {
            out = rig.step(0.01, Some(finger(1, 100 + 6 * i, 500)), None);
        }
        out
    };
    // n = 0.2 at sensitivity 0.96: just below the deadzone of 0.2 reads 0, just above rises from 0
    assert_eq!(run(0.9599, 0.2), [0.0, 0.0]);
    let above = run(0.9601, 0.2);
    assert!(above[0] > 0.0 && above[0] < 1e-3, "{above:?}");
    // the deadzone is rescaled: the output is (n - d) / (1 - d), so it reaches 1 at n = 1
    let full = run(4.8, 0.2); // n = 1.0
    assert!((full[0] - 1.0).abs() < 1e-9, "{full:?}");
    let over = run(10.0, 0.2); // n > 1: capped
    assert!((over[0] - 1.0).abs() < 1e-9, "{over:?}");
    let mid = run(2.88, 0.2); // n = 0.6
    assert!((mid[0] - 0.5).abs() < 1e-9, "{mid:?}");
}

#[test]
fn touch_max_deflection_caps_the_output() {
    let mut cfg = plain();
    cfg.max_deflection = 0.6;
    let mut rig = Rig::new(cfg);
    let out = swipe_right(&mut rig, 40, 100);
    assert!((mag(out) - 0.6).abs() < 1e-9, "{out:?}");
}

#[test]
fn touch_each_curve_at_the_corner_points() {
    let at = |c: &Curve| [0.0, 0.25, 0.5, 1.0].map(|m| curve(c, m));
    assert_eq!(at(&Curve::Linear), [0.0, 0.25, 0.5, 1.0]);
    assert_eq!(
        at(&Curve::Power { exponent: 2.0 }),
        [0.0, 0.0625, 0.25, 1.0]
    );
    let p = at(&Curve::Power { exponent: 1.5 });
    assert_eq!(p[0], 0.0);
    assert!((p[1] - 0.125).abs() < 1e-12 && (p[2] - 0.5f64.powf(1.5)).abs() < 1e-12);
    assert_eq!(p[3], 1.0);
    let half = at(&Curve::Power { exponent: 0.5 });
    assert_eq!(half, [0.0, 0.5, 0.5f64.sqrt(), 1.0]);
    let s = at(&Curve::SCurve { steepness: 2.0 });
    assert_eq!(s[0], 0.0);
    assert!((s[1] - 0.1).abs() < 1e-12, "{s:?}");
    assert_eq!((s[2], s[3]), (0.5, 1.0));
    for k in [1.0, 2.0, 3.5, 6.0] {
        let s = at(&Curve::SCurve { steepness: k });
        assert_eq!((s[0], s[2], s[3]), (0.0, 0.5, 1.0), "k={k}");
    }
    // out of range input is clamped
    assert_eq!(curve(&Curve::Linear, -3.0), 0.0);
    assert_eq!(curve(&Curve::Linear, 7.0), 1.0);
    assert_eq!(curve(&Curve::Linear, f64::NAN), 0.0);
}

#[test]
fn touch_custom_curve_interpolates_between_its_points() {
    let c = Curve::Custom {
        points: CustomPoints::new(&[(0.0, 0.0), (0.5, 0.25), (1.0, 1.0)]).unwrap(),
    };
    assert_eq!(curve(&c, 0.0), 0.0);
    assert_eq!(curve(&c, 0.25), 0.125);
    assert_eq!(curve(&c, 0.5), 0.25);
    assert_eq!(curve(&c, 0.75), 0.625);
    assert_eq!(curve(&c, 1.0), 1.0);
    // a flat part and a step
    let c = Curve::Custom {
        points: CustomPoints::new(&[(0.0, 0.0), (0.25, 0.5), (0.75, 0.5), (1.0, 1.0)]).unwrap(),
    };
    assert_eq!(curve(&c, 0.5), 0.5);
    assert_eq!(curve(&c, 0.125), 0.25);
    assert_eq!(curve(&c, 0.875), 0.75);
    // the default of a custom curve is the identity
    assert_eq!(
        CustomPoints::default().as_slice(),
        &[(0.0, 0.0), (1.0, 1.0)]
    );
}

#[test]
fn touch_the_curve_applies_after_the_deadzone_and_before_max_deflection() {
    let mut cfg = plain();
    cfg.curve = Curve::Power { exponent: 2.0 };
    cfg.deadzone = 0.2;
    cfg.max_deflection = 0.5;
    cfg.sensitivity = 2.88; // n = 0.6 at 0.3125 w/s: m = 0.5, c = 0.25, out = 0.125
    let mut rig = Rig::new(cfg);
    let mut out = [0.0; 2];
    for i in 0..8u16 {
        out = rig.step(0.01, Some(finger(1, 100 + 6 * i, 500)), None);
    }
    assert!((out[0] - 0.125).abs() < 1e-9, "{out:?}");
    let live = rig.stick.live(rig.now);
    assert!(
        (live.m - 0.5).abs() < 1e-6 && (live.c - 0.25).abs() < 1e-6,
        "{live:?}"
    );
    assert!((live.speed - 0.3125).abs() < 1e-6);
    assert!((live.out[0] - 0.125).abs() < 1e-6 && live.out[1] == 0.0);
}

#[test]
fn touch_smoothing_step_response_is_63_percent_after_one_time_constant() {
    // 3 pad units per millisecond = 1.5625 widths per second, smoothed with tau = 20 ms; the first
    // sample only lands, so the step starts with sample 1.
    let mut cfg = plain();
    cfg.smoothing_ms = 20;
    cfg.sensitivity = 0.5;
    let steady = 1.5625 * 0.5 / V_REF;
    let at = |k: u16| {
        let mut rig = Rig::new(cfg);
        let mut out = rig.step(0.001, Some(finger(1, 100, 500)), None);
        for i in 1..=k {
            out = rig.step(0.001, Some(finger(1, 100 + 3 * i, 500)), None);
        }
        out[0] / steady
    };
    let one_tau = at(20);
    assert!((one_tau - 0.632).abs() < 0.01, "{one_tau}");
    let exact = 1.0 - (-1.0f64).exp();
    assert!((one_tau - exact).abs() < 1e-9, "{one_tau} vs {exact}");
    assert!(at(100) > 0.99);
    // smoothing 0 follows at once
    let mut cfg0 = plain();
    cfg0.sensitivity = 0.5;
    let mut r0 = Rig::new(cfg0);
    r0.step(0.001, Some(finger(1, 100, 500)), None);
    let out = r0.step(0.001, Some(finger(1, 103, 500)), None);
    assert!((out[0] - steady).abs() < 1e-9, "{out:?}");
}

#[test]
fn touch_release_decays_and_snaps_to_zero() {
    let mut cfg = plain();
    cfg.release_ms = 100;
    let mut rig = Rig::new(cfg);
    let start = swipe_right(&mut rig, 30, 100);
    assert!((mag(start) - 1.0).abs() < 1e-9);
    // dt of 4 ms per lifted report; after one time constant the output is 1/e of what it was
    let mut out = start;
    let mut t = 0.0;
    let mut after_tau = None;
    let mut after_5tau = None;
    while t < 1.2 {
        out = rig.step(0.004, None, None);
        t += 0.004;
        if after_tau.is_none() && t >= 0.1 - 1e-9 {
            after_tau = Some(out);
        }
        if after_5tau.is_none() && t >= 0.5 - 1e-9 {
            after_5tau = Some(out);
        }
    }
    assert!((mag(after_tau.unwrap()) - (-1.0f64).exp()).abs() < 0.01);
    assert!(mag(after_5tau.unwrap()) < 0.01, "{after_5tau:?}");
    assert_eq!(out, [0.0, 0.0], "snapped to exactly zero");
    assert_eq!(SNAP, 0.002);
    // release 0: at once
    let mut rig = Rig::new(plain());
    swipe_right(&mut rig, 30, 100);
    assert_eq!(rig.step(DT_180, None, None), [0.0, 0.0]);
    // a long release glides for a while
    let mut cfg = plain();
    cfg.release_ms = 1000;
    let mut rig = Rig::new(cfg);
    swipe_right(&mut rig, 30, 100);
    let out = rig.step(0.05, None, None);
    assert!(out[0] > 0.9, "{out:?}");
}

#[test]
fn touch_a_second_finger_hands_over_without_a_jump() {
    let mut rig = Rig::new(plain());
    // finger A (id 1) swipes right
    for i in 0..20u16 {
        rig.step(DT_180, Some(finger(1, 100 + 16 * i, 500)), None);
    }
    // finger B (id 2) lands at the other side: A stays the tracked finger, B is ignored
    let out = rig.step(
        DT_180,
        Some(finger(1, 100 + 16 * 20, 500)),
        Some(finger(2, 1800, 100)),
    );
    assert!((mag(out) - 1.0).abs() < 1e-9, "{out:?}");
    // B moves, A keeps going: still A's velocity
    let out = rig.step(
        DT_180,
        Some(finger(1, 100 + 16 * 21, 500)),
        Some(finger(2, 1700, 300)),
    );
    assert!(
        (out[0] - 1.0).abs() < 1e-9 && out[1].abs() < 1e-9,
        "{out:?}"
    );
    // A lifts, B stays down: B becomes the finger, anchored where it is (no jump from A's speed or
    // from the distance between the fingers)
    let out = rig.step(DT_180, None, Some(finger(2, 1700, 300)));
    assert_eq!(out, [0.0, 0.0]);
    let out = rig.step(DT_180, None, Some(finger(2, 1700, 300)));
    assert_eq!(out, [0.0, 0.0]);
    // B then moves down: velocity from B's own motion only
    let out = rig.step(DT_180, None, Some(finger(2, 1700, 316)));
    assert!(out[0].abs() < 1e-9 && out[1] < -0.99, "{out:?}");
}

#[test]
fn touch_an_id_change_re_anchors() {
    let mut rig = Rig::new(plain());
    swipe_right(&mut rig, 20, 100);
    // the same slot now holds touch 5, far away: no velocity across the jump
    let out = rig.step(DT_180, Some(finger(5, 1800, 900)), None);
    assert_eq!(out, [0.0, 0.0]);
    let out = rig.step(DT_180, Some(finger(5, 1816 - 16, 900)), None);
    assert_eq!(out, [0.0, 0.0]);
    let out = rig.step(DT_180, Some(finger(5, 1800 - 16, 900)), None);
    assert!(out[0] < -0.99, "{out:?}");
}

#[test]
fn touch_a_gap_of_100_ms_re_anchors() {
    let mut rig = Rig::new(plain());
    swipe_right(&mut rig, 10, 100);
    // 90 ms later the finger is 600 units on: still one motion, and a fast one
    let out = rig.step(0.09, Some(finger(1, 100 + 160 + 600, 500)), None);
    assert!(out[0] > 0.9, "{out:?}");
    // 110 ms later: re-anchor, not a speed
    let mut rig = Rig::new(plain());
    swipe_right(&mut rig, 10, 100);
    let out = rig.step(0.11, Some(finger(1, 1800, 500)), None);
    assert_eq!(out, [0.0, 0.0]);
    assert_eq!(REANCHOR, 0.1);
    // a stalled stream longer than the stale time does not leave old motion behind either
    assert_eq!(STALE, 0.1);
    assert_eq!(DT_MAX, 0.05);
}

#[test]
fn touch_the_stale_guard_zeroes_the_output_until_a_report_comes() {
    let mut rig = Rig::new(plain());
    swipe_right(&mut rig, 20, 100);
    let t = rig.now;
    assert!((mag(rig.stick.output(t)) - 1.0).abs() < 1e-9);
    assert!((mag(rig.stick.output(t + 0.09)) - 1.0).abs() < 1e-9);
    assert_eq!(rig.stick.output(t + 0.101), [0.0, 0.0]);
    assert_eq!(rig.stick.live(t + 0.101).out, [0.0, 0.0]);
    assert_eq!(rig.stick.live(t + 0.101).speed, 0.0);
    // the stream comes back with the finger lifted and a long release: what was left of the old
    // motion is gone, it does not glide out again
    let mut cfg = plain();
    cfg.release_ms = 1000;
    let mut rig = Rig::new(cfg);
    swipe_right(&mut rig, 20, 100);
    let out = rig.step(0.5, None, None);
    assert_eq!(out, [0.0, 0.0]);
}

#[test]
fn touch_an_invalid_sample_holds_the_previous_output() {
    // A DualShock 4 report without a touch report is no sample.
    let mut rig = Rig::new(plain());
    let before = swipe_right(&mut rig, 20, 100);
    rig.now += DT_180;
    let held = rig.stick.feed(
        rig.now,
        &PadState {
            touch_valid: false,
            ..PadState::default() // the points are junk and must not be read
        },
        &rig.cfg,
    );
    assert_eq!(held, before);
    // and the next real sample carries on with no gap in the velocity
    let out = rig.step(DT_180, Some(finger(1, 100 + 16 * 21, 500)), None);
    assert!((mag(out) - 1.0).abs() < 1e-6, "{out:?}");
}

#[test]
fn touch_combine_add_clamps_to_the_unit_circle_and_max_takes_the_longer_vector() {
    let v = combine([0.8, 0.0], [0.6, 0.8], Combine::Add);
    let len = mag(v);
    assert!((len - 1.0).abs() < 1e-12, "{v:?}");
    let want = [1.4 / 1.4f64.hypot(0.8), 0.8 / 1.4f64.hypot(0.8)];
    assert!((v[0] - want[0]).abs() < 1e-12 && (v[1] - want[1]).abs() < 1e-12);
    // inside the circle: a plain sum
    assert_eq!(
        combine([0.1, 0.2], [0.3, -0.1], Combine::Add),
        [0.1 + 0.3, 0.2 - 0.1]
    );
    // opposite vectors cancel
    assert_eq!(combine([0.5, 0.0], [-0.5, 0.0], Combine::Add), [0.0, 0.0]);
    // max: whole vectors, no axis mixing
    assert_eq!(combine([0.8, 0.0], [0.0, 0.9], Combine::Max), [0.0, 0.9]);
    assert_eq!(combine([0.0, 0.95], [0.5, 0.5], Combine::Max), [0.0, 0.95]);
    // a tie keeps the physical stick
    assert_eq!(combine([0.6, 0.0], [0.0, 0.6], Combine::Max), [0.6, 0.0]);
}

// ---------------------------------------------------------------------------------- pad clock

/// A stream of reports with the pad's own timestamp, a finger moving 12 pad units per 4 ms = 1.5625
/// widths per second, and an arrival time with +-1.5 ms of jitter. Sensitivity 0.5 makes the expected
/// output 0.5208333...; if the arrival time spaced the samples it would swing by +-37 %.
fn timestamped_swipe(
    ts_start: u32,
    ts_per_report: u32,
    unit: f64,
    wrap: u64,
    n: usize,
) -> Vec<f64> {
    let mut cfg = plain();
    cfg.sensitivity = 0.5;
    let mut stick = TouchStick::new();
    let jitter = [0.0, 0.0015, -0.0015, 0.001, -0.001, 0.0005, 0.0];
    let mut outs = Vec::new();
    for i in 0..n {
        let ts = ((u64::from(ts_start) + i as u64 * u64::from(ts_per_report)) % wrap) as u32;
        let st = PadState {
            timestamp: Some(ts),
            ts_unit: unit,
            ts_wrap: wrap,
            ..pad(Some(finger(1, 100 + 12 * i as u16, 500)), None)
        };
        let arrival = 50.0 + 0.004 * i as f64 + jitter[i % jitter.len()];
        outs.push(stick.feed(arrival, &st, &cfg)[0]);
    }
    outs
}

#[test]
fn touch_pad_timestamp_spaces_the_samples_and_survives_the_u32_wrap() {
    let want = 1.5625 * 0.5 / V_REF;
    // 4 ms = 12000 ticks of 1/3 us; start 100 ticks below the wrap
    let outs = timestamped_swipe(u32::MAX - 100, 12_000, DS_TS_UNIT, DS_TS_WRAP, 120);
    for (i, o) in outs.iter().enumerate().skip(1) {
        assert!((o - want).abs() < 1e-9, "report {i}: {o} vs {want}");
    }
}

#[test]
fn touch_pad_timestamp_survives_the_u16_wrap_of_the_dualshock_4() {
    let want = 1.5625 * 0.5 / V_REF;
    // 4 ms = 750 ticks of 16/3 us; the counter wraps every 87 reports, start close to it
    let outs = timestamped_swipe(65_536 - 1000, 750, DS4_TS_UNIT, DS4_TS_WRAP, 200);
    for (i, o) in outs.iter().enumerate().skip(1) {
        assert!((o - want).abs() < 1e-9, "report {i}: {o} vs {want}");
    }
}

#[test]
fn touch_a_repeated_report_does_not_make_a_speed_or_a_zero_step() {
    // The Omega receiver sends its last report byte for byte while the pad is off: the same sensor
    // timestamp. The arrival gap spaces it, so the velocity decays instead of dividing by a zero step.
    let mut cfg = plain();
    cfg.smoothing_ms = 20;
    let mut stick = TouchStick::new();
    let mut ts = 0u32;
    let mut arrival = 10.0;
    let mut last = [0.0; 2];
    for i in 0..30u16 {
        ts += 12_000;
        arrival += 0.004;
        let st = PadState {
            timestamp: Some(ts),
            ts_unit: DS_TS_UNIT,
            ts_wrap: DS_TS_WRAP,
            ..pad(Some(finger(1, 100 + 12 * i, 500)), None)
        };
        last = stick.feed(arrival, &st, &cfg);
    }
    assert!(last[0] > 0.3);
    let frozen = PadState {
        timestamp: Some(ts),
        ts_unit: DS_TS_UNIT,
        ts_wrap: DS_TS_WRAP,
        ..pad(Some(finger(1, 100 + 12 * 29, 500)), None)
    };
    let mut prev = last[0];
    for _ in 0..50 {
        arrival += 0.004;
        let out = stick.feed(arrival, &frozen, &cfg);
        assert!(out[0].is_finite() && out[0] <= prev + 1e-12, "{out:?}");
        prev = out[0];
    }
    assert!(prev < 1e-3, "the old speed decayed away: {prev}");
}

// ------------------------------------------------------------------------------ parse to output

#[test]
fn touch_dualshock_4_with_no_touch_report_holds_the_output() {
    let cfg = plain();
    let mut stick = TouchStick::new();
    let mut arrival = 5.0;
    let mut last = [0.0; 2];
    for i in 0..20u16 {
        arrival += DT_180;
        let bytes = Ds4Report {
            touch: vec![[finger(1, 100 + 16 * i, 500), TouchPoint::default()]],
            ..Default::default()
        }
        .build();
        let st = parse_ds4(&bytes).unwrap();
        assert!(st.touch_valid);
        last = stick.feed(arrival, &st, &cfg);
    }
    assert!((mag(last) - 1.0).abs() < 1e-9);
    arrival += DT_180;
    let none = parse_ds4(&Ds4Report::default().build()).unwrap(); // num = 0
    assert!(!none.touch_valid);
    assert_eq!(stick.feed(arrival, &none, &cfg), last);
    // the next report with a touch report continues the same motion: the held report's time counts,
    // so the finger has moved two steps since the last sample
    arrival += DT_180;
    let bytes = Ds4Report {
        touch: vec![[finger(1, 100 + 16 * 21, 500), TouchPoint::default()]],
        ..Default::default()
    }
    .build();
    let out = stick.feed(arrival, &parse_ds4(&bytes).unwrap(), &cfg);
    assert!((mag(out) - 1.0).abs() < 1e-9, "{out:?}");
}

#[test]
fn touch_a_dualsense_report_drives_the_stick_end_to_end() {
    let cfg = plain();
    let mut stick = TouchStick::new();
    let mut out = [0.0; 2];
    for i in 0..30u16 {
        let bytes = DsReport {
            touch: [finger(3, 200 + 16 * i, 600 - 8 * i), TouchPoint::default()],
            ..Default::default()
        }
        .build();
        out = stick.feed(
            1.0 + DT_180 * f64::from(i),
            &parse_dualsense(&bytes).unwrap(),
            &cfg,
        );
    }
    // 1.5 widths per second right and 0.75 up: full deflection, direction (2, 1) / sqrt(5)
    assert!((out[0] - 2.0 / 5f64.sqrt()).abs() < 1e-9, "{out:?}");
    assert!((out[1] - 1.0 / 5f64.sqrt()).abs() < 1e-9, "{out:?}");
}

// --------------------------------------------------------------------------------- the converter

fn conv_with(touch: TouchCfg) -> Converter {
    Converter::from_settings(
        &Default::default(),
        &ConvSettings {
            touch,
            ..ConvSettings::default()
        },
    )
}

/// A DualSense report with a finger at (x, y) and the given physical right stick.
fn report(x: u16, y: u16, rx: u8, ry: u8, click: bool) -> PadState {
    parse_dualsense(
        &DsReport {
            rx,
            ry,
            b2: if click { 0x02 } else { 0 },
            touch: [finger(1, x, y), TouchPoint::default()],
            ..Default::default()
        }
        .build(),
    )
    .unwrap()
}

fn rstick(head: [u8; 9]) -> (i32, i32) {
    let x = i32::from(head[6]) | i32::from(head[7] & 0x0F) << 8;
    let y = i32::from(head[7] >> 4) | i32::from(head[8]) << 4;
    (x, y)
}

fn lstick(head: [u8; 9]) -> (i32, i32) {
    let x = i32::from(head[3]) | i32::from(head[4] & 0x0F) << 8;
    let y = i32::from(head[4] >> 4) | i32::from(head[5]) << 4;
    (x, y)
}

#[test]
fn touch_default_mode_ignores_the_touchpad_completely() {
    // Same reports with and without fingers, odd touch settings that only matter in joystick mode:
    // the heads are byte-identical to a converter that was never told about touch.
    let odd = TouchCfg {
        mode: TouchMode::Default,
        stick: TargetStick::Left,
        click: ClickMode::None,
        sensitivity: 9.0,
        ..TouchCfg::default()
    };
    let mut a = Converter::with_defaults();
    let mut b = conv_with(odd);
    let mut c = conv_with(TouchCfg::default());
    for i in 0..60u16 {
        let t = 1.0 + DT_180 * f64::from(i);
        let touched = report(100 + 16 * i, 500, 128 + (i % 50) as u8, 100, i % 7 == 0);
        let mut bare = touched;
        bare.touch = NO_TOUCH;
        bare.touch_valid = false;
        a.update(&bare, t);
        b.update(&touched, t);
        c.update(&touched, t);
        assert_eq!(a.head(), b.head(), "{i}");
        assert_eq!(a.head(), c.head(), "{i}");
        assert_eq!(a.payload(t)[..9], b.payload(t)[..9]);
        assert_eq!(a.payload(t), c.payload(t));
        // Capture stays on the click, whatever the touch settings say
        assert_eq!(b.head()[1] & 0x20 != 0, i % 7 == 0, "{i}");
        assert!(b.touch_live(t).is_none());
    }
}

#[test]
fn touch_joystick_mode_moves_only_the_target_stick() {
    for (target, other_is_left) in [(TargetStick::Right, true), (TargetStick::Left, false)] {
        let cfg = TouchCfg {
            stick: target,
            ..plain()
        };
        let mut conv = conv_with(cfg);
        let mut plain_conv = Converter::with_defaults();
        for i in 0..30u16 {
            let t = 1.0 + DT_180 * f64::from(i);
            let st = report(100 + 16 * i, 500, 128, 128, false);
            conv.update(&st, t);
            plain_conv.update(&st, t);
        }
        let (moved, untouched) = if other_is_left {
            (rstick(conv.head()), lstick(conv.head()))
        } else {
            (lstick(conv.head()), rstick(conv.head()))
        };
        assert_eq!(
            untouched,
            (2048, 2048),
            "{target:?}: the other stick stays at the physical value"
        );
        assert_eq!(moved, (2048 + 1792, 2048), "{target:?}: full right");
        // the physical-only converter did not move at all
        assert_eq!(rstick(plain_conv.head()), (2048, 2048));
    }
}

#[test]
fn touch_converter_adds_to_the_physical_stick_and_clamps() {
    // physical right stick pushed half right; touch pushes full right: sum clamps to the circle edge
    let mut conv = conv_with(plain());
    for i in 0..30u16 {
        conv.update(
            &report(100 + 16 * i, 500, 192, 128, false),
            1.0 + DT_180 * f64::from(i),
        );
    }
    assert_eq!(rstick(conv.head()), (2048 + 1792, 2048));
    // sideways touch with an up physical stick: the vector sum is normalised back to length 1
    let mut conv = conv_with(plain());
    for i in 0..30u16 {
        conv.update(
            &report(100 + 16 * i, 500, 128, 0, false),
            1.0 + DT_180 * f64::from(i),
        );
    }
    let (x, y) = rstick(conv.head());
    let (dx, dy) = (f64::from(x - 2048), f64::from(y - 2048));
    assert!(dx > 1000.0 && dy > 1000.0, "{dx} {dy}");
    assert!(dx.hypot(dy) <= 1792.5, "inside the unit circle: {dx} {dy}");
    assert!(dx.hypot(dy) >= 1791.0);
}

#[test]
fn touch_converter_max_takes_the_longer_vector() {
    let mut cfg = plain();
    cfg.combine = Combine::Max;
    cfg.sensitivity = 0.5; // 1.5 widths per second: touch alone is half of full
    let mut conv = conv_with(cfg);
    // physical stick at full up beats the touch: the physical vector, untouched by the touch
    for i in 0..30u16 {
        conv.update(
            &report(100 + 16 * i, 500, 128, 0, false),
            1.0 + DT_180 * f64::from(i),
        );
    }
    assert_eq!(rstick(conv.head()), stick_to_switch(128, 0, 0.0));
    // physical stick at rest: the touch alone
    let mut conv = conv_with(cfg);
    for i in 0..30u16 {
        conv.update(
            &report(100 + 16 * i, 500, 128, 128, false),
            1.0 + DT_180 * f64::from(i),
        );
    }
    let (x, y) = rstick(conv.head());
    assert_eq!(y, 2048);
    let want = 2048 + 896;
    assert!((x - want).abs() <= 1, "{x} vs {want}");
}

#[test]
fn touch_click_modes() {
    let click = |mode: ClickMode, stick: TargetStick, l3: bool| {
        let cfg = TouchCfg {
            click: mode,
            stick,
            ..plain()
        };
        let mut conv = conv_with(cfg);
        let mut st = report(100, 500, 128, 128, true);
        st.l3 = l3;
        conv.update(&st, 1.0);
        conv.head()[1]
    };
    // capture 0x20, L stick 0x08, R stick 0x04 on the shared byte
    assert_eq!(click(ClickMode::Capture, TargetStick::Right, false), 0x20);
    assert_eq!(click(ClickMode::None, TargetStick::Right, false), 0x00);
    assert_eq!(click(ClickMode::Stick, TargetStick::Right, false), 0x04);
    assert_eq!(click(ClickMode::Stick, TargetStick::Left, false), 0x08);
    // a physical L3 click is kept next to the touchpad's stick press
    assert_eq!(
        click(ClickMode::Stick, TargetStick::Right, true),
        0x04 | 0x08
    );
    assert_eq!(click(ClickMode::None, TargetStick::Right, true), 0x08);
    // without a click nothing is added
    let mut conv = conv_with(TouchCfg {
        click: ClickMode::Stick,
        ..plain()
    });
    conv.update(&report(100, 500, 128, 128, false), 1.0);
    assert_eq!(conv.head()[1], 0);
    // default mode keeps Capture whatever the click setting says
    let mut conv = conv_with(TouchCfg {
        mode: TouchMode::Default,
        click: ClickMode::Stick,
        ..plain()
    });
    conv.update(&report(100, 500, 128, 128, true), 1.0);
    assert_eq!(conv.head()[1], 0x20);
    let st = report(100, 500, 128, 128, true);
    assert_eq!(map_buttons(&st, Layout::Positional, 30)[1], 0x20);
}

#[test]
fn touch_converter_stale_guard_drops_the_touch_after_100_ms_without_reports() {
    let mut conv = conv_with(plain());
    for i in 0..30u16 {
        conv.update(
            &report(100 + 16 * i, 500, 128, 128, false),
            1.0 + DT_180 * f64::from(i),
        );
    }
    let t = 1.0 + DT_180 * 29.0;
    assert_eq!(
        rstick(conv.payload(t)[..9].try_into().unwrap()),
        (3840, 2048)
    );
    // a keep-alive 90 ms later still carries the touch, 101 ms later it does not
    assert_eq!(
        rstick(conv.payload(t + 0.09)[..9].try_into().unwrap()),
        (3840, 2048)
    );
    assert_eq!(
        rstick(conv.payload(t + 0.101)[..9].try_into().unwrap()),
        (2048, 2048)
    );
    assert_eq!(rstick(conv.head()), (2048, 2048));
    let live = conv.touch_live(t + 0.101).unwrap();
    assert_eq!((live.out, live.speed), ([0.0, 0.0], 0.0));
    // default mode has no live touch
    assert!(Converter::with_defaults().touch_live(0.0).is_none());
}

#[test]
fn touch_converter_decays_on_repeated_reports_and_follows_live_settings() {
    let mut cfg = plain();
    cfg.release_ms = 100;
    let mut conv = conv_with(cfg);
    for i in 0..30u16 {
        conv.update(
            &report(100 + 16 * i, 500, 128, 128, false),
            1.0 + DT_180 * f64::from(i),
        );
    }
    assert_eq!(rstick(conv.head()), (3840, 2048));
    // finger lifts; the same "no finger" report repeats (a repeat carries no motion, but decays)
    let lifted = {
        let mut s = report(0, 0, 128, 128, false);
        s.touch = NO_TOUCH;
        s
    };
    let mut x = i32::MAX;
    for i in 0..250u16 {
        conv.update(&lifted, 2.0 + 0.004 * f64::from(i));
        let (nx, _) = rstick(conv.head());
        assert!(nx <= x, "monotone decay");
        x = nx;
    }
    assert_eq!(x, 2048, "decayed to center");
    // switching the mode off at run time: back to the plain pad, state cleared
    let mut conv = conv_with(plain());
    for i in 0..30u16 {
        conv.update(
            &report(100 + 16 * i, 500, 128, 128, false),
            1.0 + DT_180 * f64::from(i),
        );
    }
    assert_eq!(rstick(conv.head()), (3840, 2048));
    conv.set_settings(&ConvSettings::default());
    assert_eq!(
        rstick(conv.head()),
        (2048, 2048),
        "the head follows without a new report"
    );
    conv.set_settings(&ConvSettings {
        touch: plain(),
        ..ConvSettings::default()
    });
    assert_eq!(
        rstick(conv.head()),
        (2048, 2048),
        "no old motion comes back"
    );
}

// ------------------------------------------------------------------------------------- properties

fn arb_curve() -> impl Strategy<Value = Curve> {
    prop_oneof![
        Just(Curve::Linear),
        (0.2f64..=5.0).prop_map(|exponent| Curve::Power { exponent }),
        (1.0f64..=6.0).prop_map(|steepness| Curve::SCurve { steepness }),
        Just(Curve::Custom {
            points: CustomPoints::new(&[(0.0, 0.1), (0.3, 0.2), (0.6, 0.9), (1.0, 1.0)]).unwrap()
        }),
    ]
}

proptest! {
    /// Whatever the pad does, the output is finite and never longer than the maximum deflection.
    #[test]
    fn touch_output_is_finite_and_bounded(
        curve in arb_curve(),
        sensitivity in 0.1f64..=10.0,
        deadzone in 0.0f64..=0.5,
        max_deflection in 0.1f64..=1.0,
        smoothing_ms in 0u16..=200,
        release_ms in 0u16..=1000,
        invert_y in any::<bool>(),
        steps in proptest::collection::vec(
            (0.0f64..0.3, any::<bool>(), 0u8..4, 0u16..4096, 0u16..4096, any::<bool>(), any::<bool>()),
            1..200,
        ),
    ) {
        let cfg = TouchCfg {
            mode: TouchMode::Joystick, sensitivity, deadzone, max_deflection, smoothing_ms,
            release_ms, invert_y, curve, ..TouchCfg::default()
        };
        prop_assert!(cfg.validate().is_ok());
        let mut stick = TouchStick::new();
        let mut now = 0.0;
        for (dt, valid, id, x, y, second, down) in steps {
            now += dt;
            let p0 = TouchPoint { active: down, id, x, y };
            let p1 = TouchPoint { active: second, id: id.wrapping_add(1), x: y, y: x };
            let st = PadState { touch: [p0, p1], touch_valid: valid, ..PadState::default() };
            let out = stick.feed(now, &st, &cfg);
            prop_assert!(out[0].is_finite() && out[1].is_finite());
            prop_assert!(mag(out) <= max_deflection + 1e-9, "{out:?}");
            let live = stick.live(now);
            prop_assert!((0.0..=1.0).contains(&live.m) && (0.0..=1.0).contains(&live.c));
        }
    }
}

// --------------------------------------------------------------------------------------- fixture

const FIXTURE_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../src/ui/touch_curve.fixture.json"
);

/// Curve kinds with parameters that are exact in binary, so the front end reads the same numbers
/// (a custom curve's points are f32 in Rust).
fn fixture_curves() -> Vec<(&'static str, Curve)> {
    let custom = |p: &[(f32, f32)]| Curve::Custom {
        points: CustomPoints::new(p).unwrap(),
    };
    vec![
        ("linear", Curve::Linear),
        ("power_1_5", Curve::Power { exponent: 1.5 }),
        ("power_2", Curve::Power { exponent: 2.0 }),
        ("power_0_5", Curve::Power { exponent: 0.5 }),
        ("power_0_25", Curve::Power { exponent: 0.25 }),
        ("power_5", Curve::Power { exponent: 5.0 }),
        ("s_curve_1", Curve::SCurve { steepness: 1.0 }),
        ("s_curve_2", Curve::SCurve { steepness: 2.0 }),
        ("s_curve_4", Curve::SCurve { steepness: 4.0 }),
        ("s_curve_6", Curve::SCurve { steepness: 6.0 }),
        ("custom_identity", custom(&[(0.0, 0.0), (1.0, 1.0)])),
        (
            "custom_knee",
            custom(&[(0.0, 0.0), (0.5, 0.25), (1.0, 1.0)]),
        ),
        (
            "custom_plateau",
            custom(&[(0.0, 0.0), (0.25, 0.5), (0.75, 0.5), (1.0, 1.0)]),
        ),
        (
            "custom_eight",
            custom(&[
                (0.0, 0.125),
                (0.125, 0.125),
                (0.25, 0.375),
                (0.5, 0.5),
                (0.625, 0.75),
                (0.75, 0.75),
                (0.875, 0.875),
                (1.0, 1.0),
            ]),
        ),
    ]
}

/// `{"curves": [{"name", "curve": {kind, ...}, "samples": [101 values at m = 0, 0.01 .. 1]}]}`.
fn fixture_value() -> serde_json::Value {
    let curves: Vec<serde_json::Value> = fixture_curves()
        .into_iter()
        .map(|(name, c)| {
            let samples: Vec<f64> = (0..=100).map(|i| curve(&c, f64::from(i) / 100.0)).collect();
            serde_json::json!({ "name": name, "curve": c, "samples": samples })
        })
        .collect();
    serde_json::json!({
        "note": "Generated by bridge-core: cargo test -p bridge-core --test touch -- --ignored --exact write_curve_fixture. Do not edit.",
        "curves": curves,
    })
}

#[test]
#[ignore = "writes app/src/ui/touch_curve.fixture.json"]
fn write_curve_fixture() {
    let mut text = serde_json::to_string_pretty(&fixture_value()).unwrap();
    text.push('\n');
    std::fs::write(FIXTURE_PATH, text).expect("write the fixture");
}

#[test]
fn touch_curve_fixture_is_current() {
    let text = std::fs::read_to_string(FIXTURE_PATH).unwrap_or_else(|e| {
        panic!(
            "{FIXTURE_PATH}: {e}; run: cargo test -p bridge-core --test touch -- --ignored --exact write_curve_fixture"
        )
    });
    let committed: serde_json::Value = serde_json::from_str(&text).expect("the fixture is JSON");
    assert_eq!(
        committed,
        fixture_value(),
        "touch_curve.fixture.json is out of date: run cargo test -p bridge-core --test touch -- --ignored --exact write_curve_fixture"
    );
    // the front end reads each curve back through serde: the JSON of every curve parses
    for c in committed["curves"].as_array().unwrap() {
        let parsed: Curve = serde_json::from_value(c["curve"].clone()).unwrap();
        assert!(parsed.validate().is_ok());
        assert_eq!(c["samples"].as_array().unwrap().len(), 101);
    }
}
