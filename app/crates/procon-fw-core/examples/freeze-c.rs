//! Writes the C-output fixtures `tests/golden/c_parity_<module>.json` (docs/V2-DESIGN.md 3.12.2):
//! seeded inputs and the outputs of the C modules, in the layout of the other goldens (one top-level
//! key per line, one case per line). `tests/c_frozen.rs` replays them without a C compiler, so they
//! keep the C behaviour as the oracle after the C firmware is deleted.
//!
//! ```text
//! cargo run -p procon-fw-core --features c-parity --example freeze-c            # write
//! cargo run -p procon-fw-core --features c-parity --example freeze-c -- --check # compare, write nothing
//! ```
//!
//! The inputs are drawn with proptest's deterministic runner, so a second run gives the same bytes.
//! A case where Rust and C disagree is an error: a fixture never records a mismatch.
//!
//! **Fixtures are frozen** (`tests/golden_frozen.rs` pins their SHA-256): running this tool again
//! after they are committed is only for a deliberate change, which also changes the pinned hashes.
#![allow(unsafe_code)] // the C modules are called through `c_side`

#[path = "../tests/c_parity/c_side.rs"]
mod c_side;
#[path = "../tests/common/mod.rs"]
mod common;
#[path = "../tests/common/strategies.rs"]
mod strategies;

use std::path::PathBuf;

use proptest::strategy::{Strategy, ValueTree};
use proptest::test_runner::TestRunner;

use common::{case_to_json, file_to_json, fixture_file, rust_eval, Kind, MODULES};

/// Cases stored per kind. The sessions are long, so fewer of them.
fn count(kind: Kind) -> usize {
    match kind {
        Kind::Defaults => 1,
        Kind::Crc8 | Kind::RtcfgSanitize | Kind::Parser => 150,
        Kind::RtcfgApply | Kind::ReportBuild | Kind::StatsPack | Kind::InfoPack => 400,
        Kind::ReportElapsed => 300,
        Kind::ReportSession => 40,
        Kind::SpiRead | Kind::Watch => 80,
        Kind::Txq => 60,
        Kind::PaceFn => 300,
        Kind::PaceBackoff | Kind::PaceAlign => 150,
    }
}

fn main() {
    let check = std::env::args().any(|a| a == "--check");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden");
    let mut failed = false;

    for module in MODULES {
        let mut cases = Vec::new();
        let mut sources: Vec<&str> = Vec::new();
        for kind in Kind::ALL.into_iter().filter(|k| k.module() == module) {
            if !sources.contains(&kind.c_source()) {
                sources.push(kind.c_source());
            }
            let mut runner = TestRunner::deterministic();
            let strategy = strategies::strategy(kind);
            for n in 0..count(kind) {
                let input = strategy.new_tree(&mut runner).expect("a value").current();
                let c = c_side::c_eval(kind, &input);
                let r = rust_eval(kind, &input);
                if c != r {
                    eprintln!(
                        "MISMATCH {} case {n}:\n  input {input:?}\n  C     {c:?}\n  Rust  {r:?}",
                        kind.name()
                    );
                    std::process::exit(1);
                }
                cases.push(case_to_json(kind, &input, &c));
            }
        }
        let text = file_to_json(module, &sources, &cases);
        let path = dir.join(fixture_file(module));
        if check {
            let have = std::fs::read_to_string(&path)
                .unwrap_or_default()
                .replace("\r\n", "\n");
            if have == text {
                println!("same    {} ({} cases)", path.display(), cases.len());
            } else {
                println!("DIFFERS {}", path.display());
                failed = true;
            }
        } else {
            std::fs::create_dir_all(&dir).expect("tests/golden");
            std::fs::write(&path, &text).expect("write the fixture");
            println!(
                "wrote   {} ({} cases, {} bytes)",
                path.display(),
                cases.len(),
                text.len()
            );
        }
    }
    if failed {
        std::process::exit(1);
    }
}
