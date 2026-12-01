//! The golden fixtures are frozen. They were generated from the Python reference at commit `8950b84`,
//! which was removed afterwards, so they are the only record of a second implementation. This test
//! pins each file by SHA-256 (of the LF-normalised text); see `tests/golden/README.md`.

use sha2::{Digest, Sha256};

/// File name and the SHA-256 of its content with CRLF turned into LF.
const FROZEN: &[(&str, &str, &str)] = &[
    (
        "convert.json",
        include_str!("golden/convert.json"),
        "ac468029a3b1aeae71e5f0e3dea3f7a656c5704e88549c6b1e4b4d9ac66da0a8",
    ),
    (
        "imu.json",
        include_str!("golden/imu.json"),
        "148de242efd71fee864aed6db48c9f095ed537ac27995323bc97fbf359a47b16",
    ),
    (
        "rumble.json",
        include_str!("golden/rumble.json"),
        "37728ae835d0c736bdb19397e75cec682dca50c607917504df2b9c10b14c289e",
    ),
    (
        "stats.json",
        include_str!("golden/stats.json"),
        "5d76a98563dc1491f358e63ba461dc5b3854fd22d5f3e5bad8721dd12e377922",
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
