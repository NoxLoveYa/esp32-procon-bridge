//! The C-output fixtures are frozen. They hold the output of the C firmware's pure modules (commit
//! `8950b84`) for seeded inputs, so they stay the oracle after the C code is deleted. This test pins
//! each file by SHA-256 (of the LF-normalised text); see `tests/golden/README.md`.

use sha2::{Digest, Sha256};

/// File name and the SHA-256 of its content with CRLF turned into LF.
const FROZEN: &[(&str, &str, &str)] = &[
    (
        "c_parity_defaults.json",
        include_str!("golden/c_parity_defaults.json"),
        "aa19dfff783fdbe54eb94c497325257d40dace972a6b48fbe2acd6c43a8171f3",
    ),
    (
        "c_parity_frame_parser.json",
        include_str!("golden/c_parity_frame_parser.json"),
        "230eeff6439f203bd9b5075af028f4bbd704d811ff1a64d6c431e41f3780aaba",
    ),
    (
        "c_parity_info.json",
        include_str!("golden/c_parity_info.json"),
        "723d1c86cf268e7e2a447cf49a310669748ad768d89c4f26ab9e5cb69b147975",
    ),
    (
        "c_parity_pace.json",
        include_str!("golden/c_parity_pace.json"),
        "8cc7ee5312171df761be11ad898a25bac83075cf3d26ec220d5438f201498087",
    ),
    (
        "c_parity_report.json",
        include_str!("golden/c_parity_report.json"),
        "f4a86b9c12b63d785935a11f0083b38e0e024afe7c8b4076af5323833fd41ed9",
    ),
    (
        "c_parity_rtcfg.json",
        include_str!("golden/c_parity_rtcfg.json"),
        "fe33acba5ddd72a8af02e6dd560eb0153f6286109d5f8925d3aa15813e491171",
    ),
    // Not from C: hand-checked, added in 0.5.1 for the cases of c_parity_rtcfg.json that changed on purpose
    // (tests/sniff_auto_fixture.rs).
    (
        "sniff_auto_rtcfg.json",
        include_str!("golden/sniff_auto_rtcfg.json"),
        "d0a9dc00738ca14109c9ab3705cc24c22847ab2da69834ff1e3f0c7b15542629",
    ),
    (
        "c_parity_spi_image.json",
        include_str!("golden/c_parity_spi_image.json"),
        "c4a9fec362c036bbe5a94488cea0bb214c9482c818b88b46ad39ad68251678a5",
    ),
    (
        "c_parity_stats.json",
        include_str!("golden/c_parity_stats.json"),
        "56f35179fa4a809c3ea69776dcc4cc4363f916d0df30c4edde3983ebdef75e9c",
    ),
    (
        "c_parity_watch.json",
        include_str!("golden/c_parity_watch.json"),
        "a487846bdf168be6b090633620afd672daaf2a8bd0340d6b0f6192b7c71bb266",
    ),
];

fn sha256_lf(text: &str) -> String {
    let normalised = text.replace("\r\n", "\n");
    Sha256::digest(normalised.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn golden_fixtures_are_frozen() {
    for (name, text, want) in FROZEN {
        let got = sha256_lf(text);
        assert_eq!(
            &got, want,
            "golden fixtures are frozen: never edit them; add a new fixture with a hand-checked \
             expectation instead (tests/golden/{name}, sha256 {got})"
        );
    }
}

/// Every `c_parity_*.json` in the folder has a row above, so a new fixture cannot go unpinned.
#[test]
fn every_fixture_file_is_pinned() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden");
    let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
        .expect("tests/golden")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".json"))
        .collect();
    on_disk.sort();
    let mut pinned: Vec<String> = FROZEN.iter().map(|(n, _, _)| (*n).to_owned()).collect();
    pinned.sort();
    let unpinned: Vec<_> = on_disk.iter().filter(|n| !pinned.contains(n)).collect();
    assert!(
        unpinned.is_empty(),
        "fixture files without a hash row in golden_frozen.rs: {unpinned:?}"
    );
}
