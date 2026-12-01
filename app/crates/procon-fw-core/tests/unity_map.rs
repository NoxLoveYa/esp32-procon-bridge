//! `unity_map_complete` (docs/V2-DESIGN.md 3.12.1): every case of the C firmware's Unity suites is
//! accounted for in `UNITY_MAP.md`, either by the Rust test that ports it or by a stated reason why
//! it has none.
//!
//! The C names come from the `RUN_TEST(name)` lines of `firmware/test/**/*.c`. WP14 deletes those files
//! and switches this test to the frozen list `tests/unity_tests.txt`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// The repository root: `app/crates/procon-fw-core` is three levels down.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn c_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            c_files(&path, out);
        } else if path.extension().is_some_and(|x| x == "c") {
            out.push(path);
        }
    }
}

/// Suite file name -> the names of its `RUN_TEST(name)` lines, in order.
fn unity_cases() -> BTreeMap<String, Vec<String>> {
    let mut files = Vec::new();
    c_files(&root().join("firmware").join("test"), &mut files);
    let mut suites = BTreeMap::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a C test file");
        let mut names = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            // the `#define RUN_TEST(...)` of Unity itself is not a case
            if let Some(rest) = line.strip_prefix("RUN_TEST(") {
                let name = rest.split(')').next().unwrap_or_default().trim();
                names.push(name.to_owned());
            }
        }
        let suite = file.file_name().unwrap().to_string_lossy().into_owned();
        suites.insert(suite, names);
    }
    suites
}

/// One row of `UNITY_MAP.md`.
struct Row {
    /// What the second cell says (a Rust test, or "none" and a reason).
    cell: String,
}

/// Suite file name -> Unity name -> row, from the sections `## test_x.c (n)`.
fn map_rows() -> BTreeMap<String, BTreeMap<String, Row>> {
    let text = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("UNITY_MAP.md"))
        .expect("UNITY_MAP.md");
    let mut suites: BTreeMap<String, BTreeMap<String, Row>> = BTreeMap::new();
    let mut suite = None::<String>;
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            suite = h
                .split_whitespace()
                .next()
                .filter(|s| s.starts_with("test_") && s.ends_with(".c"))
                .map(str::to_owned);
            continue;
        }
        let Some(suite) = &suite else { continue };
        let Some(row) = line.strip_prefix("| `test_") else {
            continue;
        };
        let (name, rest) = row
            .split_once("` |")
            .expect("a row: | `test_name` | cell |");
        let cell = rest.trim().trim_end_matches('|').trim().to_owned();
        let name = format!("test_{name}");
        let prev = suites
            .entry(suite.clone())
            .or_default()
            .insert(name.clone(), Row { cell });
        assert!(prev.is_none(), "{suite}: {name} has two rows");
    }
    suites
}

/// The backticked Rust tests of a cell: (crate, module, test name), in order.
fn rust_tests(cell: &str) -> Vec<(String, String, String)> {
    let mut krate = String::new();
    let mut out = Vec::new();
    for (n, token) in cell.split('`').enumerate() {
        if n % 2 == 0 || token.is_empty() {
            continue; // outside the backticks
        }
        let parts: Vec<&str> = token.split("::").collect();
        match parts.as_slice() {
            [module, "tests", name] => {
                out.push((krate.clone(), (*module).to_owned(), (*name).to_owned()));
            }
            [only] if only.starts_with("procon-") => krate = (*only).to_owned(),
            _ => {}
        }
    }
    out
}

/// The source file of a module of a crate.
fn module_source(krate: &str, module: &str) -> PathBuf {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let src = crates.join(krate).join("src");
    let file = src.join(format!("{module}.rs"));
    if file.exists() {
        file
    } else {
        src.join(module).join("mod.rs")
    }
}

/// `fn name(` exists in the module's source and is a test.
fn is_test_fn(source: &str, name: &str) -> bool {
    let needle = format!("fn {name}(");
    let lines: Vec<&str> = source.lines().collect();
    lines.iter().enumerate().any(|(n, line)| {
        line.contains(&needle)
            && lines[n.saturating_sub(3)..n]
                .iter()
                .any(|l| l.trim_start().starts_with("#[test]"))
    })
}

#[test]
fn unity_map_complete() {
    let cases = unity_cases();
    let rows = map_rows();
    assert!(!cases.is_empty(), "no Unity suite under firmware/test");

    let mut problems = Vec::new();
    let (mut total, mut ported, mut excluded) = (0, 0, 0);
    for (suite, names) in &cases {
        let mapped = rows.get(suite);
        total += names.len();
        for name in names {
            let Some(row) = mapped.and_then(|m| m.get(name)) else {
                problems.push(format!("{suite}: {name} has no row in UNITY_MAP.md"));
                continue;
            };
            if row.cell.starts_with("none") {
                excluded += 1;
                // "none (C only): <reason>": the reason has to say something
                if row.cell.len() < 40 {
                    problems.push(format!("{suite}: {name} is excluded without a reason"));
                }
                continue;
            }
            let tests = rust_tests(&row.cell);
            if tests.is_empty() {
                problems.push(format!("{suite}: {name} names no Rust test: {}", row.cell));
            }
            for (krate, module, test) in tests {
                let path = module_source(&krate, &module);
                match fs::read_to_string(&path) {
                    Ok(source) if is_test_fn(&source, &test) => {}
                    Ok(_) => problems.push(format!(
                        "{suite}: {name} -> {krate} {module}::tests::{test} is not a #[test] fn of {}",
                        path.display()
                    )),
                    Err(e) => problems.push(format!(
                        "{suite}: {name} -> {krate} {module}: {} ({e})",
                        path.display()
                    )),
                }
            }
            ported += 1;
        }
        // a row for a test that no longer exists, or a section whose count drifted
        for name in mapped.into_iter().flat_map(|m| m.keys()) {
            if !names.contains(name) {
                problems.push(format!("{suite}: the map has {name}, the C suite does not"));
            }
        }
    }
    for suite in rows.keys() {
        if !cases.contains_key(suite) {
            problems.push(format!(
                "UNITY_MAP.md has a section for {suite}, which is not a suite"
            ));
        }
    }
    println!(
        "unity map: {total} of {total} cases accounted for ({ported} with a Rust test, {excluded} excluded with a reason)"
    );
    assert!(
        problems.is_empty(),
        "UNITY_MAP.md is out of step with firmware/test:\n  {}",
        problems.join("\n  ")
    );
}

/// The design's 137 are the six suites other than the INFO one that firmware 0.3.0 added (13).
#[test]
fn the_design_count_of_137_still_holds() {
    let cases = unity_cases();
    let counts: Vec<(&str, usize)> = cases.iter().map(|(s, n)| (s.as_str(), n.len())).collect();
    let design: usize = counts
        .iter()
        .filter(|(s, _)| *s != "test_info.c")
        .map(|(_, n)| n)
        .sum();
    assert_eq!(design, 137, "{counts:?}");
    assert_eq!(cases.get("test_info.c").map(Vec::len), Some(13));
    assert_eq!(cases.get("test_pace.c").map(Vec::len), Some(47));
}
