//! Byte-exact checks against `tests/golden/convert.json`, a frozen fixture generated from the Python reference
//! (`parsers.py`, `convert.py`) at commit `8950b84`; see `tests/golden/README.md`. Everything is exact except sticks
//! with a deadzone above 0, which may differ by one count: Python's `math.hypot` is not the C `hypot`.

use bridge_core::convert::{map_buttons, stick_to_switch, Layout, AXIS_F};
use bridge_core::imu::{
    ImuClock, ImuConverter, ACCEL_LSB_PER_G, COS_T, GYRO_LSB_PER_DPS, IMU_PERIOD, IMU_STALL,
    NEUTRAL_IMU, SIN_T, TILT_DEG,
};
use bridge_core::parse::{
    build_rumble_report, guess_format, is_bluetooth_report, parse_calibration, parse_report,
    Format, ImuCalibration, PadState, DS4_TS_UNIT, DS4_TS_WRAP, DS_RUMBLE_LEN, DS_TS_UNIT,
    DS_TS_WRAP, KNOWN_DEVICES, NO_RUMBLE,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const GOLDEN: &str = include_str!("golden/convert.json");

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex length");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn f(bits: u64) -> f64 {
    f64::from_bits(bits)
}

fn fmt(name: &str) -> Format {
    Format::from_name(name).unwrap_or_else(|| panic!("format {name}"))
}

#[derive(Deserialize)]
struct Consts {
    sin_t_bits: u64,
    cos_t_bits: u64,
    tilt_deg_bits: u64,
    accel_lsb_per_g_bits: u64,
    gyro_lsb_per_dps_bits: u64,
    ds_ts_unit_bits: u64,
    ds_ts_wrap: u64,
    ds4_ts_unit_bits: u64,
    ds4_ts_wrap: u64,
    stick_center: i32,
    stick_range: i32,
    neutral_imu: [i16; 6],
    imu_period_bits: u64,
    imu_stall_bits: u64,
    clock_max_step_bits: u64,
    clock_max_lag_bits: u64,
    clock_rate_window: u64,
    clock_rate_limits_bits: [u64; 2],
    known_devices: Vec<(u16, u16, String)>,
    no_rumble: Vec<(u16, u16)>,
}

/// A JSON array `[lx, ly, rx, ry, l2, r2, hat, buttons mask, gyro, accel, timestamp, ts_unit bits, ts_wrap]`
/// (serde reads a struct from an array in field order; a 13-tuple has no `Debug`).
#[derive(Deserialize, Debug, PartialEq)]
struct StateRow {
    lx: u8,
    ly: u8,
    rx: u8,
    ry: u8,
    l2: u8,
    r2: u8,
    hat: u8,
    mask: u32,
    gyro: [i16; 3],
    accel: [i16; 3],
    timestamp: Option<u32>,
    ts_unit_bits: u64,
    ts_wrap: u64,
}
/// `[report hex, ds4_bluetooth, from_device, gyro_bias, gyro_dps_per_lsb, accel_bias, accel_g_per_lsb]` (bits)
type CalRow = (String, bool, bool, [u64; 3], [u64; 3], [u64; 3], [u64; 3]);

#[derive(Deserialize)]
struct Golden {
    consts: Consts,
    axis_f_bits: Vec<u64>,
    stick_table_sha256: String,
    stick_spot: Vec<[i32; 4]>,
    stick_deadzones_bits: Vec<u64>,
    stick_dz: Vec<[i32; 5]>,
    /// `[mask, hat, l2, r2, layout index, threshold, out hex]`
    buttons: Vec<(u32, u8, u8, u8, usize, u8, String)>,
    parse: Vec<(String, String, Option<StateRow>)>,
    /// `[report hex, guess, is_bluetooth(dualsense), is_bluetooth(ds4)]`
    guess: Vec<(String, Option<String>, bool, bool)>,
    calibrations: Vec<CalRow>,
    imu_cals: Vec<(String, bool)>,
    /// `[cal index, gyro x3, accel x3, out x6]`
    imu_convert: Vec<[i32; 13]>,
    rumble_reports: Vec<(String, u8, u8, String)>,
}

fn golden() -> Golden {
    serde_json::from_str(GOLDEN).expect("convert.json parses")
}

fn state_row(st: &PadState) -> StateRow {
    StateRow {
        lx: st.lx,
        ly: st.ly,
        rx: st.rx,
        ry: st.ry,
        l2: st.l2,
        r2: st.r2,
        hat: st.hat,
        mask: st.buttons_mask(),
        gyro: st.gyro,
        accel: st.accel,
        timestamp: st.timestamp,
        ts_unit_bits: st.ts_unit.to_bits(),
        ts_wrap: st.ts_wrap,
    }
}

fn cal_row(report: &[u8], ds4_bt: bool) -> CalRow {
    let c = parse_calibration(report, ds4_bt);
    let b = |v: [f64; 3]| v.map(f64::to_bits);
    (
        hex(report),
        ds4_bt,
        c.from_device,
        b(c.gyro_bias),
        b(c.gyro_dps_per_lsb),
        b(c.accel_bias),
        b(c.accel_g_per_lsb),
    )
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn constants_match_python() {
    let c = golden().consts;
    assert_eq!(SIN_T.to_bits(), c.sin_t_bits);
    assert_eq!(COS_T.to_bits(), c.cos_t_bits);
    assert_eq!(TILT_DEG.to_bits(), c.tilt_deg_bits);
    assert_eq!(ACCEL_LSB_PER_G.to_bits(), c.accel_lsb_per_g_bits);
    assert_eq!(GYRO_LSB_PER_DPS.to_bits(), c.gyro_lsb_per_dps_bits);
    assert_eq!(DS_TS_UNIT.to_bits(), c.ds_ts_unit_bits);
    assert_eq!(DS_TS_WRAP, c.ds_ts_wrap);
    assert_eq!(DS4_TS_UNIT.to_bits(), c.ds4_ts_unit_bits);
    assert_eq!(DS4_TS_WRAP, c.ds4_ts_wrap);
    assert_eq!(bridge_core::convert::STICK_CENTER, c.stick_center);
    assert_eq!(bridge_core::convert::STICK_RANGE, c.stick_range);
    assert_eq!(NEUTRAL_IMU, c.neutral_imu);
    assert_eq!(IMU_PERIOD.to_bits(), c.imu_period_bits);
    assert_eq!(IMU_STALL.to_bits(), c.imu_stall_bits);
    assert_eq!(ImuClock::MAX_STEP.to_bits(), c.clock_max_step_bits);
    assert_eq!(ImuClock::MAX_LAG.to_bits(), c.clock_max_lag_bits);
    assert_eq!(ImuClock::RATE_WINDOW, c.clock_rate_window);
    assert_eq!(
        [
            ImuClock::RATE_LIMITS.0.to_bits(),
            ImuClock::RATE_LIMITS.1.to_bits()
        ],
        c.clock_rate_limits_bits
    );
    let mut known: Vec<(u16, u16, String)> = KNOWN_DEVICES
        .iter()
        .map(|((v, p), fmt)| (*v, *p, fmt.name().to_owned()))
        .collect();
    known.sort();
    assert_eq!(known, c.known_devices);
    let mut no_rumble: Vec<(u16, u16)> = NO_RUMBLE.to_vec();
    no_rumble.sort();
    assert_eq!(no_rumble, c.no_rumble);
}

#[test]
fn axis_table_matches_python_bit_for_bit() {
    let g = golden();
    assert_eq!(g.axis_f_bits.len(), 256);
    for (v, bits) in g.axis_f_bits.iter().enumerate() {
        assert_eq!(AXIS_F[v].to_bits(), *bits, "AXIS_F[{v}]");
    }
}

#[test]
fn full_stick_table_hash_matches_python() {
    // Deadzone 0, all 65536 (x, y) pairs: x outer, y inner, (sx, sy) as u16 LE.
    let mut h = Sha256::new();
    for x in 0..=255u8 {
        for y in 0..=255u8 {
            let (sx, sy) = stick_to_switch(x, y, 0.0);
            h.update((sx as u16).to_le_bytes());
            h.update((sy as u16).to_le_bytes());
        }
    }
    assert_eq!(hex(&h.finalize()), golden().stick_table_sha256);
}

#[test]
fn stick_spot_entries_are_exact() {
    for [x, y, sx, sy] in golden().stick_spot {
        assert_eq!(
            stick_to_switch(x as u8, y as u8, 0.0),
            (sx, sy),
            "({x}, {y})"
        );
    }
}

#[test]
fn sticks_with_a_deadzone_are_within_one_count() {
    let g = golden();
    let (mut exact, mut off_by_one) = (0, 0);
    for [zi, x, y, sx, sy] in &g.stick_dz {
        let dz = f(g.stick_deadzones_bits[*zi as usize]);
        let (rx, ry) = stick_to_switch(*x as u8, *y as u8, dz);
        assert!(
            (rx - sx).abs() <= 1 && (ry - sy).abs() <= 1,
            "deadzone {dz} ({x}, {y}): rust ({rx}, {ry}) python ({sx}, {sy})"
        );
        if (rx, ry) == (*sx, *sy) {
            exact += 1;
        } else {
            off_by_one += 1;
        }
    }
    // hypot differs from Python's in the last bit for a handful of points at most
    assert!(
        off_by_one * 200 < exact,
        "{off_by_one} off by one, {exact} exact"
    );
}

#[test]
fn button_mapping_is_exact() {
    let g = golden();
    assert!(g.buttons.len() > 2000);
    for (mask, hat, l2, r2, layout, thr, want) in &g.buttons {
        let mut st = PadState {
            hat: *hat,
            l2: *l2,
            r2: *r2,
            ..PadState::default()
        };
        st.set_buttons_mask(*mask);
        let layout = [Layout::Positional, Layout::Label][*layout];
        assert_eq!(
            hex(&map_buttons(&st, layout, *thr)),
            *want,
            "mask {mask:#x} hat {hat} l2 {l2} r2 {r2} {layout:?} thr {thr}"
        );
    }
}

#[test]
fn report_parsing_is_exact() {
    let g = golden();
    let mut parsed = 0;
    for (name, data, want) in &g.parse {
        let data = unhex(data);
        let got = parse_report(fmt(name), &data).as_ref().map(state_row);
        assert_eq!(got, *want, "{name} {}", hex(&data));
        parsed += usize::from(want.is_some());
    }
    assert!(
        parsed > 30 && parsed < g.parse.len(),
        "{parsed} of {} parse",
        g.parse.len()
    );
}

#[test]
fn format_guessing_and_bluetooth_detection_are_exact() {
    for (data, guess, bt_ds, bt_ds4) in golden().guess {
        let data = unhex(&data);
        assert_eq!(
            guess_format(&data).map(Format::name),
            guess.as_deref(),
            "{}",
            hex(&data)
        );
        assert_eq!(is_bluetooth_report(Format::DualSense, &data), bt_ds);
        assert_eq!(is_bluetooth_report(Format::Ds4, &data), bt_ds4);
    }
}

#[test]
fn calibration_parsing_is_exact_to_the_bit() {
    let g = golden();
    let valid = g.calibrations.iter().filter(|r| r.2).count();
    assert!(
        valid > 20 && valid < g.calibrations.len(),
        "{valid} valid of {}",
        g.calibrations.len()
    );
    for row in &g.calibrations {
        let report = unhex(&row.0);
        assert_eq!(cal_row(&report, row.1), *row, "{}", row.0);
    }
}

#[test]
fn imu_conversion_is_exact() {
    let g = golden();
    let convs: Vec<ImuConverter> = g
        .imu_cals
        .iter()
        .map(|(rep, bt)| ImuConverter::new(&parse_calibration(&unhex(rep), *bt)))
        .collect();
    assert_eq!(convs.len(), 5);
    assert!(!convs[4].calibration().from_device);
    assert_eq!(*convs[4].calibration(), ImuCalibration::default());
    assert!(g.imu_convert.len() > 900);
    for r in &g.imu_convert {
        let gyro = [r[1] as i16, r[2] as i16, r[3] as i16];
        let accel = [r[4] as i16, r[5] as i16, r[6] as i16];
        let want: Vec<i32> = r[7..].to_vec();
        let got: Vec<i32> = convs[r[0] as usize]
            .convert(gyro, accel)
            .iter()
            .map(|v| i32::from(*v))
            .collect();
        assert_eq!(got, want, "cal {} gyro {gyro:?} accel {accel:?}", r[0]);
    }
}

#[test]
fn rumble_output_reports_are_exact() {
    for (name, left, right, want) in golden().rumble_reports {
        let mut buf = [0u8; DS_RUMBLE_LEN];
        let n = build_rumble_report(fmt(&name), left, right, &mut buf);
        assert_eq!(hex(&buf[..n]), want, "{name} {left} {right}");
    }
}
