//! Differential tests: the pure C modules of `firmware/src` (compiled by `build.rs` with `cc`) against
//! `procon-fw-core`, on random inputs (docs/V2-DESIGN.md 3.12.2). Only with the feature `c-parity`; it
//! needs a C compiler. Every property runs [`strategies::CASES`] (10,000) cases, and
//! `every_property_runs_at_least_10000_cases` asserts it.
//!
//! The inputs come from `tests/common/strategies.rs`; the outputs of both sides are lists of
//! observations (integers and byte strings) built the same way (`common::rust_eval`,
//! `c_side::c_eval`). `cargo run -p procon-fw-core --features c-parity --example freeze-c` stores the
//! C outputs, so `tests/c_frozen.rs` keeps checking them when the C code is gone.
//!
//! `pace.c` has three kinds: the stateless functions in random order (`PaceFn`), back-off walks
//! (`PaceBackoff`) and alignment walks (`PaceAlign`). Their strategies draw times on the edges of
//! every comparison (see `strategies.rs`), and `pace_boundary_inputs_match` repeats the edge cases
//! by hand.
#![allow(unsafe_code)] // test code only: the C modules are called through `c_side`

#[path = "../common/mod.rs"]
mod common;
#[path = "../common/strategies.rs"]
mod strategies;

mod c_side;

use std::sync::atomic::{AtomicU32, Ordering};

use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};

use common::{rust_eval, Kind, Obs};

fn config() -> Config {
    Config {
        cases: strategies::CASES,
        // shrinking a Vec<Obs> only cuts bytes: a short budget keeps a failure readable
        max_shrink_iters: 200,
        failure_persistence: None,
        ..Config::default()
    }
}

/// Run one property: the C side and the Rust side give the same observations.
fn check(kind: Kind) {
    let ran = AtomicU32::new(0);
    let mut runner = TestRunner::new(config());
    runner
        .run(&strategies::strategy(kind), |input| {
            ran.fetch_add(1, Ordering::Relaxed);
            let c = c_side::c_eval(kind, &input);
            let r = rust_eval(kind, &input);
            prop_assert_eq!(c, r, "{} input {:?}", kind.name(), input);
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{}: {e}", kind.name()));
    assert_eq!(
        ran.load(Ordering::Relaxed),
        strategies::CASES,
        "{}",
        kind.name()
    );
}

macro_rules! property {
    ($($name:ident => $kind:expr),+ $(,)?) => {
        $( #[test] fn $name() { check($kind); } )+
    };
}

property! {
    crc8_matches => Kind::Crc8,
    frame_parser_matches_esp_parser => Kind::Parser,
    rtcfg_apply_matches => Kind::RtcfgApply,
    rtcfg_sanitize_matches => Kind::RtcfgSanitize,
    pro_build_full_matches => Kind::ReportBuild,
    pro_elapsed_us_matches => Kind::ReportElapsed,
    pro_handle_output_sessions_match => Kind::ReportSession,
    spi_image_read_matches => Kind::SpiRead,
    stats_pack_matches => Kind::StatsPack,
    txq_sequences_match => Kind::Txq,
    link_watch_poll_sequences_match => Kind::Watch,
    info_pack_matches_encode_info => Kind::InfoPack,
    pace_functions_match => Kind::PaceFn,
    pace_backoff_walks_match => Kind::PaceBackoff,
    pace_align_walks_match => Kind::PaceAlign,
}

#[test]
fn every_property_runs_at_least_10000_cases() {
    assert!(
        config().cases >= 10_000,
        "the c-parity properties must run >= 10,000 cases"
    );
    assert_eq!(strategies::CASES, config().cases);
}

#[test]
fn the_defaults_of_config_h_equal_the_rust_defaults() {
    let c = c_side::c_eval(Kind::Defaults, &[]);
    assert_eq!(c, rust_eval(Kind::Defaults, &[]));
    assert!(c.len() > 40);
}

#[test]
fn pro_input_neutral_matches() {
    let c = c_side::c_neutral_payload();
    assert_eq!(c, procon_fw_core::report::ProInput::neutral().to_payload());
}

/// The scenarios of the Unity suites, run through the differential harness too: a hand-picked input
/// per case kind (the random properties would take a long time to find an exact boundary such as
/// "15001 us" or "exactly 10 reports").
#[test]
fn boundary_inputs_match() {
    use common::{b, i};
    let neutral = procon_fw_core::report::ProInput::neutral().to_payload();
    let mut cases: Vec<(Kind, Vec<Obs>)> = Vec::new();
    for elapsed in [
        0u32, 1, 14_999, 15_000, 15_001, 30_000, 66_000, 99_999, 100_000, 250_000,
    ] {
        for mode in 0..=3 {
            for imu in [false, true] {
                cases.push((
                    Kind::ReportBuild,
                    vec![b(neutral), i(0x42), i(elapsed), i(mode), i(imu)],
                ));
            }
        }
    }
    for (now, last) in [
        (5_000_000u32, 0u32),
        (5_015_000, 5_000_000),
        (5_400_000, 5_000_000),
        (1000, 0xFFFF_FFF6),
        (5_000_000, 5_010_000),
        (1000, 1000),
    ] {
        cases.push((Kind::ReportElapsed, vec![i(now), i(last), i(15_000)]));
    }
    for key in [0u8, 1, 2, 3, 4, 5, 0x7F, 0xFE, 0xFF] {
        for value in [0u16, 1, 2, 3, 6, 100, 101, 256, 257, 0xBEEF, 0xFFFF] {
            cases.push((
                Kind::RtcfgApply,
                vec![i(6), i(1), i(2), i(0), i(key), i(value)],
            ));
        }
    }
    for (kind, input) in cases {
        assert_eq!(
            c_side::c_eval(kind, &input),
            rust_eval(kind, &input),
            "{} {:?}",
            kind.name(),
            input
        );
    }
}

/// The edges of every comparison in `pace.c`, one by one, C against Rust: equal clocks, one tick
/// either side, the half range of a signed difference, and the 32-bit wrap. The random properties
/// reach them too (`strategies::edge`); this keeps them in one place that fails with a short input.
#[test]
fn pace_boundary_inputs_match() {
    use common::{
        i, ALIGN_DISARM, ALIGN_WAIT, BACKOFF_RECOVER, BACKOFF_REFUSAL, BACKOFF_RESET,
        PACE_ARRIVAL_WAIT, PACE_GAP_AFTER_GOOD_STREAK, PACE_GAP_AFTER_REFUSAL, PACE_GAP_WAIT,
        PACE_HOLD_WAIT, PACE_PERIOD_UPDATE, PACE_TICK_ADVANCE, PACE_TICK_DUE, PACE_TICK_WAIT,
    };
    // the clock readings that matter: equal, +-1, around the half range, around the wrap
    let near = |x: u32| [x.wrapping_sub(1), x, x.wrapping_add(1)];
    let mut fns: Vec<Obs> = Vec::new();
    for last in [
        0u32,
        1,
        1000,
        0x7FFF_FFFF,
        0x8000_0000,
        0xFFFF_F000,
        u32::MAX,
    ] {
        for gap in [0u32, 1, 8, 15, 100, 4_294_967, 4_294_968, u32::MAX] {
            let span = gap.wrapping_mul(1000);
            for delta in near(span).into_iter().chain([
                0,
                1,
                0x7FFF_FFFF,
                0x8000_0000,
                0x8000_0001,
                u32::MAX,
            ]) {
                let now = last.wrapping_add(delta);
                fns.extend([i(PACE_GAP_WAIT), i(now), i(last), i(gap), i(0), i(0)]);
                for (keepalive, pending) in [(15u32, false), (15, true), (gap, false), (0, false)] {
                    fns.extend([
                        i(PACE_ARRIVAL_WAIT),
                        i(now),
                        i(last),
                        i(gap),
                        i(keepalive),
                        i(pending),
                    ]);
                }
            }
        }
        for now in near(last).into_iter().chain([0, u32::MAX]) {
            for op in [PACE_TICK_WAIT, PACE_TICK_ADVANCE] {
                fns.extend([i(op), i(last), i(now), i(0), i(0), i(0)]);
            }
            fns.extend([i(PACE_TICK_DUE), i(now), i(8), i(0), i(0), i(0)]);
        }
    }
    for dt in [0u32, 499, 500, 501, 19_999, 20_000, 20_001, u32::MAX] {
        for period in [0u32, 1, 4000, 0x7FFF_FFFF, 0x8000_0000, u32::MAX] {
            fns.extend([i(PACE_PERIOD_UPDATE), i(period), i(dt), i(0), i(0), i(0)]);
        }
    }
    for (gap, max) in [
        (8u32, 100u32),
        (50, 100),
        (51, 100),
        (99, 100),
        (100, 100),
        (101, 100),
    ] {
        fns.extend([i(PACE_GAP_AFTER_REFUSAL), i(gap), i(max), i(0), i(0), i(0)]);
    }
    for (gap, floor) in [(15u32, 8u32), (16, 8), (17, 8), (10, 8), (7, 8), (20, 12)] {
        fns.extend([
            i(PACE_GAP_AFTER_GOOD_STREAK),
            i(gap),
            i(floor),
            i(0),
            i(0),
            i(0),
        ]);
    }
    // the hold: ends exactly now, one ms away, the ms count wraps, a negative clock
    for now_us in [
        0i64,
        999,
        1000,
        5_000_500,
        0xFFFF_FFF0 * 1000,
        0xFFFF_FFFF * 1000 + 999,
        0x1_0000_0000 * 1000,
        -1,
        -1000,
        -1_500,
    ] {
        for until in [0u32, 1, 5000, 5001, 5045, 0xFFFF_FFF0, 0x54, u32::MAX] {
            fns.extend([i(PACE_HOLD_WAIT), i(now_us), i(until), i(0), i(0), i(0)]);
        }
    }
    for chunk in fns.chunks(common::PACE_FN_IN * 64) {
        assert_eq!(
            c_side::c_eval(Kind::PaceFn, chunk),
            rust_eval(Kind::PaceFn, chunk),
            "{chunk:?}"
        );
    }

    // the back-off: a refusal on the edge of the window, before the doubling, at it; recovery one
    // microsecond short of the quiet time and on it
    let t = 1_000_000u32;
    for (call, now) in [
        (t, t),
        (t - 1, t + 199_999),
        (t, t + 199_999),
        (t, t + 200_000),
        (t - 1, t + 200_000),
        (t + 1, t + 200_000),
        (t + 5, t + 3),
        (t.wrapping_sub(u32::MAX), t),
    ] {
        let walk: Vec<Obs> = [
            [BACKOFF_RESET, 8, 0, 0, 0],
            [BACKOFF_REFUSAL, t.into(), t.into(), 100, 200],
            [BACKOFF_REFUSAL, call.into(), now.into(), 100, 200],
            [BACKOFF_RECOVER, (now + 399_999).into(), 8, 400, 0],
            [BACKOFF_RECOVER, (now + 400_000).into(), 8, 400, 0],
            [BACKOFF_RECOVER, (now + 800_000).into(), 8, 400, 0],
        ]
        .into_iter()
        .flatten()
        .map(i)
        .collect();
        assert_eq!(
            c_side::c_eval(Kind::PaceBackoff, &walk),
            rust_eval(Kind::PaceBackoff, &walk),
            "{walk:?}"
        );
    }
    // the same around the wrap of the clock
    let t = 0u32.wrapping_sub(50_000);
    let at = |d: u32| i64::from(t.wrapping_add(d));
    let walk: Vec<Obs> = [
        [BACKOFF_REFUSAL, at(0), at(0), 100, 200],
        [BACKOFF_REFUSAL, at(60_000), at(100_000), 100, 200],
        [BACKOFF_RECOVER, at(100_000 + 399_999), 8, 400, 0],
        [BACKOFF_RECOVER, at(100_000 + 400_000), 8, 400, 0],
    ]
    .into_iter()
    .flatten()
    .map(i)
    .collect();
    assert_eq!(
        c_side::c_eval(Kind::PaceBackoff, &walk),
        rust_eval(Kind::PaceBackoff, &walk)
    );

    // the alignment: the age at and around the trigger, the deferral limit and the settle margin,
    // then the same frame on, before and after its deadline
    let mut walk: Vec<Obs> = Vec::new();
    for age in (595u32..=605)
        .chain(3399..=3401)
        .chain(3699..=3701)
        .chain(4299..=4301)
        .chain([0, 1, 1999, 2000, 2001, u32::MAX, 0x8000_0000])
    {
        let now = 20_000u32;
        let arrival = now.wrapping_sub(age);
        for (min_age, max_defer, settle) in
            [(600u32, 3500u32, 300u32), (0, 2000, 300), (600, 3400, 0)]
        {
            walk.extend([i(ALIGN_DISARM), i(0), i(0), i(0), i(0), i(0), i(0)]);
            for later in [0u32, 1, 100, 1999, 2000, 2001, 3499, 3500, 3501, 4000] {
                walk.extend([
                    i(ALIGN_WAIT),
                    i(now.wrapping_add(later)),
                    i(arrival),
                    i(4000),
                    i(min_age),
                    i(max_defer),
                    i(settle),
                ]);
            }
        }
    }
    for chunk in walk.chunks(common::PACE_ALIGN_IN * 31) {
        assert_eq!(
            c_side::c_eval(Kind::PaceAlign, chunk),
            rust_eval(Kind::PaceAlign, chunk)
        );
    }
}
