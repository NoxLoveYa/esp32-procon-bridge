//! Replays the traces of `tests/golden/imu.json` (a frozen fixture generated from the Python reference's
//! `convert.py` at commit `8950b84`, see `tests/golden/README.md`) through `Converter` and compares every 45-byte INPUT payload with
//! Python's: the pad clock, the resampler window, the repeat filter and the stall logic must agree to
//! the byte. With a deadzone above 0 the two stick values may differ by one count (`hypot`); every other
//! byte is exact.
//!
//! Two kinds of trace: `events` (arrival time and report bytes of every update, and the payload
//! requested at a time) and `ramp` (a pad-clock drift stream the test regenerates from its parameters,
//! with Python's payload at checkpoints; the parameters are stored in the file).

use std::collections::BTreeMap;

use bridge_core::convert::{Converter, Layout};
use bridge_core::parse::{
    parse_calibration, parse_report, Format, ImuCalibration, PadState, DS_TS_UNIT, DS_TS_WRAP,
};
use serde::Deserialize;
use serde_json::Value;

const GOLDEN: &str = include_str!("golden/imu.json");

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex length");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[derive(Deserialize)]
struct Final {
    use_device: bool,
    good: u64,
    bad: u64,
}

#[derive(Deserialize)]
struct Meta {
    name: String,
    kind: String,
    events: String,
    #[serde(rename = "final")]
    fin: Final,
    // kind == "events"
    fmt: Option<String>,
    layout: Option<String>,
    deadzone_bits: Option<u64>,
    threshold: Option<u8>,
    cal_report: Option<String>,
    ds4_bt_cal: Option<bool>,
    // kind == "ramp"
    base_bits: Option<u64>,
    step_bits: Option<u64>,
    ppm: Option<i32>,
    count: Option<u32>,
}

#[derive(Deserialize)]
struct Golden {
    traces: Vec<Meta>,
    #[serde(flatten)]
    events: BTreeMap<String, Value>,
}

fn golden() -> Golden {
    serde_json::from_str(GOLDEN).expect("imu.json parses")
}

fn stick(p: &[u8; 45], at: usize) -> (i32, i32) {
    let (b0, b1, b2) = (i32::from(p[at]), i32::from(p[at + 1]), i32::from(p[at + 2]));
    (b0 | (b1 & 0x0F) << 8, b1 >> 4 | b2 << 4)
}

/// Exact, or with the sticks within one count when a deadzone is on.
fn payload_matches(got: &[u8; 45], want: &[u8], deadzone: bool) -> bool {
    if !deadzone {
        return got[..] == *want;
    }
    let Ok(want) = <&[u8; 45]>::try_from(want) else {
        return false;
    };
    let close = |at: usize| {
        let (g, w) = (stick(got, at), stick(want, at));
        (g.0 - w.0).abs() <= 1 && (g.1 - w.1).abs() <= 1
    };
    got[..3] == want[..3] && close(3) && close(6) && got[9..] == want[9..]
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn check_final(meta: &Meta, conv: &Converter) {
    assert_eq!(
        (conv.clock.use_device, conv.clock.good, conv.clock.bad),
        (meta.fin.use_device, meta.fin.good, meta.fin.bad),
        "{}: ImuClock state at the end",
        meta.name
    );
}

fn replay_events(meta: &Meta, events: &Value) -> (usize, usize) {
    let events: Vec<(u8, u64, String)> = serde_json::from_value(events.clone()).unwrap();
    let fmt = Format::from_name(meta.fmt.as_deref().unwrap()).unwrap();
    let layout = match meta.layout.as_deref().unwrap() {
        "positional" => Layout::Positional,
        "label" => Layout::Label,
        other => panic!("layout {other}"),
    };
    let deadzone = f64::from_bits(meta.deadzone_bits.unwrap());
    let cal = meta
        .cal_report
        .as_deref()
        .map_or_else(ImuCalibration::default, |h| {
            parse_calibration(&unhex(h), meta.ds4_bt_cal.unwrap())
        });
    let mut conv = Converter::new(&cal, layout, deadzone, meta.threshold.unwrap());
    let (mut updates, mut payloads) = (0, 0);
    for (n, (op, t, data)) in events.iter().enumerate() {
        let t = f64::from_bits(*t);
        match op {
            0 => {
                let st = parse_report(fmt, &unhex(data))
                    .unwrap_or_else(|| panic!("{} #{n}: report parses", meta.name));
                conv.update(&st, t);
                updates += 1;
            }
            1 => {
                let got = conv.payload(t);
                assert!(
                    payload_matches(&got, &unhex(data), deadzone > 0.0),
                    "{} event #{n} (t={t}):\n rust   {}\n python {data}",
                    meta.name,
                    hex(&got)
                );
                payloads += 1;
            }
            other => panic!("op {other}"),
        }
    }
    check_final(meta, &conv);
    (updates, payloads)
}

fn replay_ramp(meta: &Meta, events: &Value) -> (usize, usize) {
    let events: Vec<(u32, String)> = serde_json::from_value(events.clone()).unwrap();
    let base = f64::from_bits(meta.base_bits.unwrap());
    let step = f64::from_bits(meta.step_bits.unwrap());
    let scale = 1.0 + f64::from(meta.ppm.unwrap()) * 1e-6;
    let n = meta.count.unwrap();
    let mut conv = Converter::with_defaults();
    let mut next = events.iter().peekable();
    let mut payloads = 0;
    for i in 0..n {
        let arrival = base + step * f64::from(i);
        let ticks =
            (f64::from(i) * step * scale / DS_TS_UNIT).round_ties_even() as u64 % DS_TS_WRAP;
        let st = PadState {
            gyro: [0, (100 * (i % 100) + 1) as i16, 0],
            accel: [0, 8192, 0],
            timestamp: Some(ticks as u32),
            ts_unit: DS_TS_UNIT,
            ts_wrap: DS_TS_WRAP,
            ..PadState::default()
        };
        conv.update(&st, arrival);
        if next.peek().is_some_and(|(at, _)| *at == i) {
            let (_, want) = next.next().unwrap();
            let got = conv.payload(arrival);
            assert!(
                payload_matches(&got, &unhex(want), false),
                "{} report #{i}:\n rust   {}\n python {want}",
                meta.name,
                hex(&got)
            );
            payloads += 1;
        }
    }
    assert!(next.next().is_none(), "{}: unused checkpoints", meta.name);
    check_final(meta, &conv);
    (n as usize, payloads)
}

fn replay(name: &str) -> (usize, usize) {
    let g = golden();
    let meta = g
        .traces
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("trace {name}"));
    let events = &g.events[&meta.events];
    match meta.kind.as_str() {
        "events" => replay_events(meta, events),
        "ramp" => replay_ramp(meta, events),
        other => panic!("trace kind {other}"),
    }
}

#[test]
fn every_trace_replays_to_python_s_payloads() {
    let g = golden();
    assert!(g.traces.len() >= 13, "{} traces", g.traces.len());
    let mut names: Vec<&str> = g.traces.iter().map(|m| m.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), g.traces.len(), "trace names are unique");
    let mut total = 0;
    for meta in &g.traces {
        let events = &g.events[&meta.events];
        let (updates, payloads) = match meta.kind.as_str() {
            "events" => replay_events(meta, events),
            _ => replay_ramp(meta, events),
        };
        assert!(updates > 0 && payloads > 0, "{}", meta.name);
        total += payloads;
    }
    assert!(total > 3000, "{total} payloads compared");
}

#[test]
fn steady_250hz_dualsense() {
    replay("steady_250hz_dualsense");
}

#[test]
fn burst_after_stall() {
    replay("burst_after_stall_dualsense");
}

#[test]
fn ds4_counter_wrap_usb_and_bluetooth() {
    replay("ds4_counter_wrap_usb");
    replay("ds4_counter_wrap_bt");
}

#[test]
fn ds4_stall_longer_than_one_counter_wrap() {
    replay("ds4_stall_longer_than_one_wrap");
}

#[test]
fn pad_clock_drift_plus_and_minus_30_ppm_over_30_seconds() {
    replay("drift_plus_30ppm");
    replay("drift_minus_30ppm");
    replay("drift_0ppm");
}

#[test]
fn pad_off_identical_repeats_become_a_stall() {
    replay("pad_off_identical_repeats");
}

#[test]
fn constant_timestamp_with_moving_imu_drops_the_pad_clock() {
    replay("constant_timestamp_moving_imu");
}

#[test]
fn reports_without_a_timestamp_use_arrival_time() {
    replay("no_timestamp_short_dualsense");
}

#[test]
fn calibrated_device_with_label_layout_and_deadzone() {
    replay("calibrated_dualsense_label_deadzone");
}

#[test]
fn heavy_arrival_jitter_and_a_gap() {
    replay("heavy_jitter_and_gap_dualsense");
}
