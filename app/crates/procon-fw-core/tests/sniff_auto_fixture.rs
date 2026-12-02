//! The hand-checked fixture of key 0x04 in firmware 0.5.1 (`tests/golden/sniff_auto_rtcfg.json`): 0 always
//! active, 1 allow, 2 auto and the default, 3 and up rejected. It replaces the frozen C cases of
//! `c_parity_rtcfg.json` that changed on purpose, which `c_frozen.rs` no longer replays
//! (`common::changed_in_0_5_1`, `tests/golden/README.md`).

mod common;

use common::{cases_from_json, rust_eval, Kind};

const FIXTURE: &str = include_str!("golden/sniff_auto_rtcfg.json");

#[test]
fn the_hand_checked_sniff_cases_hold() {
    let cases = cases_from_json(FIXTURE);
    assert!(cases.len() >= 14);
    for (n, case) in cases.iter().enumerate() {
        assert_eq!(
            rust_eval(case.kind, &case.input),
            case.output,
            "case {n} ({}): input {:?}",
            case.kind.name(),
            case.input
        );
    }
}

/// The fixture covers what changed: the value 2 accepted, 3 rejected, the reset to 2, the bad value that
/// `sanitize` replaces by 2, and the frozen cases that left the replay are exactly the kinds it holds.
#[test]
fn the_fixture_covers_what_left_the_frozen_replay() {
    let new = cases_from_json(FIXTURE);
    assert!(new.iter().any(|c| c.kind == Kind::RtcfgApply
        && c.input[4].int() == 4
        && c.input[5].int() == 2
        && c.output[0].int() == 1));
    assert!(new.iter().any(|c| c.kind == Kind::RtcfgApply
        && c.input[4].int() == 4
        && c.input[5].int() == 3
        && c.output[0].int() == 0));
    assert!(new
        .iter()
        .any(|c| c.kind == Kind::RtcfgApply && c.input[4].int() == 0xFF && c.output[4].int() == 2));
    assert!(new
        .iter()
        .any(|c| c.kind == Kind::RtcfgSanitize && c.input[3].int() >= 3 && c.output[3].int() == 2));
    // What left the frozen replay is of a kind the new fixture has, and it is a small part of the file.
    let frozen = cases_from_json(include_str!("golden/c_parity_rtcfg.json"));
    let changed: Vec<_> = frozen
        .iter()
        .filter(|c| common::changed_in_0_5_1(c) != common::Changed::No)
        .collect();
    assert!(
        !changed.is_empty(),
        "the frozen file has cases that changed"
    );
    assert!(
        changed.len() * 3 < frozen.len() * 2,
        "{} of {} frozen cases changed: the rest is still checked against C",
        changed.len(),
        frozen.len()
    );
    for c in changed {
        assert!(new.iter().any(|n| n.kind == c.kind));
    }
}
