//! Replays the C-output fixtures `tests/golden/c_parity_*.json` without a C compiler: for every stored
//! case, the Rust code gives exactly the observations the C module gave (docs/V2-DESIGN.md 3.12.2).
//!
//! These fixtures outlive the C firmware: after it is deleted they are the record of what the C modules
//! did. They are frozen (`tests/golden_frozen.rs`); `tests/golden/README.md` has the rule.

mod common;

use common::{cases_from_json, rust_eval, Kind, Obs};

fn replay(module: &str, text: &str, min_cases: usize) {
    let cases = cases_from_json(text);
    assert!(
        cases.len() >= min_cases,
        "{module}: {} cases, expected at least {min_cases}",
        cases.len()
    );
    for (n, case) in cases.iter().enumerate() {
        assert_eq!(
            case.kind.module(),
            module,
            "{module} case {n}: a {} case is in the wrong file",
            case.kind.name()
        );
        let mut got = rust_eval(case.kind, &case.input);
        // What changed on purpose in 0.5.1 (key 0x04 = 2, auto) is out of the replay, as little as
        // possible: the sniff column, or the whole case when its answer flipped. The new fixture
        // `sniff_auto_rtcfg.json` holds the new answers (tests/golden/README.md, step 2 and 3).
        let mut want = case.output.clone();
        match common::changed_in_0_5_1(case) {
            common::Changed::No => {}
            common::Changed::Whole => continue,
            common::Changed::Column(col) => {
                got[col] = Obs::I(0);
                want[col] = Obs::I(0);
            }
        }
        assert_eq!(
            got,
            want,
            "{module} case {n} ({}): Rust differs from the stored C output\n  input {:?}",
            case.kind.name(),
            case.input
        );
    }
}

macro_rules! frozen {
    ($($name:ident: $module:literal, $min:expr;)+) => {
        $(
            #[test]
            fn $name() {
                replay(
                    $module,
                    include_str!(concat!("golden/c_parity_", $module, ".json")),
                    $min,
                );
            }
        )+

        /// Every module of `common::MODULES` has a replay above (a new one needs a line in `frozen!`).
        #[test]
        fn every_module_is_replayed() {
            let replayed: &[&str] = &[$($module),+];
            for m in common::MODULES {
                assert!(replayed.contains(&m), "module {m} has no replay test");
            }
            assert_eq!(replayed.len(), common::MODULES.len());
        }
    };
}

frozen! {
    c_defaults_are_the_rust_defaults: "defaults", 1;
    c_frame_parser_and_crc8_match: "frame_parser", 300;
    c_rtcfg_matches: "rtcfg", 550;
    c_report_matches: "report", 700;
    c_spi_image_matches: "spi_image", 80;
    c_stats_and_txq_match: "stats", 450;
    c_link_watch_matches: "watch", 80;
    c_info_pack_matches: "info", 400;
    c_pace_matches: "pace", 600;
}

/// Every kind of case appears in the fixtures, so none of the replays is empty by accident.
#[test]
fn every_kind_has_cases() {
    let all = [
        ("defaults", include_str!("golden/c_parity_defaults.json")),
        (
            "frame_parser",
            include_str!("golden/c_parity_frame_parser.json"),
        ),
        ("rtcfg", include_str!("golden/c_parity_rtcfg.json")),
        ("report", include_str!("golden/c_parity_report.json")),
        ("spi_image", include_str!("golden/c_parity_spi_image.json")),
        ("stats", include_str!("golden/c_parity_stats.json")),
        ("watch", include_str!("golden/c_parity_watch.json")),
        ("info", include_str!("golden/c_parity_info.json")),
        ("pace", include_str!("golden/c_parity_pace.json")),
    ];
    let mut seen = std::collections::BTreeSet::new();
    for (_, text) in all {
        for c in cases_from_json(text) {
            seen.insert(c.kind.name());
        }
    }
    for kind in Kind::ALL {
        assert!(
            seen.contains(kind.name()),
            "no stored case of kind {}",
            kind.name()
        );
    }
}

/// The fixtures exercise what they are for: sessions with replies, parsers that deliver frames,
/// INFO payloads that were accepted and ones that were refused, pace walks that double, halve and
/// defer.
#[test]
fn the_fixtures_are_not_vacuous() {
    let report = cases_from_json(include_str!("golden/c_parity_report.json"));
    let replies = report
        .iter()
        .filter(|c| c.kind == Kind::ReportSession)
        .flat_map(|c| c.output.chunks(common::STEP_OUT))
        .filter(|step| step[0].int() == 1)
        .count();
    assert!(
        replies > 200,
        "only {replies} subcommand replies in the session fixtures"
    );

    let parser = cases_from_json(include_str!("golden/c_parity_frame_parser.json"));
    let delivered: i64 = parser
        .iter()
        .filter(|c| c.kind == Kind::Parser)
        .map(|c| c.output[c.output.len() - 5].int())
        .sum();
    assert!(
        delivered > 100,
        "the parser fixtures deliver only {delivered} frames"
    );

    let info = cases_from_json(include_str!("golden/c_parity_info.json"));
    let accepted = info.iter().filter(|c| c.output[0].int() > 0).count();
    let refused = info.len() - accepted;
    assert!(
        accepted > 50 && refused > 50,
        "info: {accepted} accepted, {refused} refused"
    );

    // pace: waits that are neither always 0 nor always the whole gap, back-offs that double and
    // halve, alignments that defer and then send on the deadline
    let pace = cases_from_json(include_str!("golden/c_parity_pace.json"));
    let fn_outputs: Vec<i64> = pace
        .iter()
        .filter(|c| c.kind == Kind::PaceFn)
        .flat_map(|c| c.output.iter().map(Obs::int))
        .collect();
    let zero = fn_outputs.iter().filter(|&&v| v == 0).count();
    assert!(
        zero > 300 && fn_outputs.len() - zero > 300,
        "pace functions: {zero} zeros of {}",
        fn_outputs.len()
    );
    let (mut doublings, mut halvings, mut ignored) = (0, 0, 0);
    for c in pace.iter().filter(|c| c.kind == Kind::PaceBackoff) {
        for (op, out) in c
            .input
            .chunks(common::PACE_BACKOFF_IN)
            .zip(c.output.chunks(6))
        {
            match (op[0].int(), out[0].int()) {
                (common::BACKOFF_REFUSAL, 1) => doublings += 1,
                (common::BACKOFF_REFUSAL, _) => ignored += 1,
                (common::BACKOFF_RECOVER, 1) => halvings += 1,
                _ => {}
            }
        }
    }
    assert!(
        doublings > 100 && halvings > 100 && ignored > 100,
        "back-off walks: {doublings} doublings, {halvings} halvings, {ignored} ignored refusals"
    );
    let (mut deferrals, mut sent_on_deadline) = (0, 0);
    for c in pace.iter().filter(|c| c.kind == Kind::PaceAlign) {
        let mut armed_before = false;
        for (op, out) in c
            .input
            .chunks(common::PACE_ALIGN_IN)
            .zip(c.output.chunks(4))
        {
            if op[0].int() == common::ALIGN_WAIT {
                if out[0].int() > 0 {
                    deferrals += 1;
                } else if armed_before {
                    sent_on_deadline += 1;
                }
            }
            armed_before = out[1].int() != 0;
        }
    }
    assert!(
        deferrals > 200 && sent_on_deadline > 50,
        "align walks: {deferrals} deferrals, {sent_on_deadline} sends of an armed frame"
    );

    let stats = cases_from_json(include_str!("golden/c_parity_stats.json"));
    assert!(stats
        .iter()
        .any(|c| c.kind == Kind::StatsPack && c.output[0].bytes().contains(&0xFF)));
}
