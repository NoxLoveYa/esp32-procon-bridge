//! The golden fixtures are frozen. They were generated from the Python reference at commit `8950b84`,
//! which was removed afterwards, so they are the only record of a second implementation. This test
//! pins each file by SHA-256 (of the LF-normalised text); see `tests/golden/README.md`.

use sha2::{Digest, Sha256};

/// File name and the SHA-256 of its content with CRLF turned into LF.
const FROZEN: &[(&str, &str, &str)] = &[
    (
        "protocol.json",
        include_str!("golden/protocol.json"),
        "480c096d19853167c44a9b7fbc4d5a1f1cc6ef12dd7cedffc53cfaaf2d55cd28",
    ),
    // Not from Python: hand-checked, added in 0.5.1 (sniff takes 0..2); tests/golden.rs `config_keys_of_0_5_1`.
    (
        "config_keys_0_5_1.json",
        include_str!("golden/config_keys_0_5_1.json"),
        "bfbf0b623434dd0f710b4d60e7b7927a6a2b15c1aa0da640e2d344f4b6d750cc",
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
