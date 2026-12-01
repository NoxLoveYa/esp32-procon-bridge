//! Exact checks against `tests/golden/rumble.json`, a frozen fixture generated from the Python reference's
//! `convert.py` at commit `8950b84`: every amplitude to the bit, then the motor values.

use bridge_core::rumble::{amp_from_code, decode_actuator, decode_rumble, rumble_to_motors};
use serde::Deserialize;

const GOLDEN: &str = include_str!("golden/rumble.json");

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex length");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[derive(Deserialize)]
struct Golden {
    /// `[code, amplitude bits]`
    amp: Vec<(i32, u64)>,
    /// `[byte 0, byte 1, byte 2, byte 3, amplitude bits]`
    actuators: Vec<(u8, u8, u8, u8, u64)>,
    /// `[payload hex, left bits, right bits, large motor, small motor]`
    motors: Vec<(String, u64, u64, u8, u8)>,
}

fn golden() -> Golden {
    serde_json::from_str(GOLDEN).expect("rumble.json parses")
}

#[test]
fn amplitude_table_matches_python_to_the_bit() {
    let g = golden();
    assert!(g.amp.len() > 130);
    for (code, bits) in &g.amp {
        assert_eq!(amp_from_code(*code).to_bits(), *bits, "code {code}");
    }
}

#[test]
fn actuator_decode_matches_python_over_the_byte_grid() {
    let g = golden();
    assert!(g.actuators.len() > 2000);
    for (b0, b1, b2, b3, bits) in &g.actuators {
        // byte 0 (HF frequency low) never changes the amplitude: Python was asked with 0, Rust gets the random one
        for first in [0, *b0] {
            assert_eq!(
                decode_actuator(&[first, *b1, *b2, *b3]).to_bits(),
                *bits,
                "{first:02x} {b1:02x} {b2:02x} {b3:02x}"
            );
        }
    }
}

#[test]
fn rumble_payloads_decode_to_the_same_motors() {
    let g = golden();
    assert_eq!(g.motors.len(), 500);
    let mut nonzero = 0;
    for (payload, left, right, large, small) in &g.motors {
        let p = unhex(payload);
        let (l, r) = decode_rumble(&p).unwrap();
        assert_eq!((l.to_bits(), r.to_bits()), (*left, *right), "{payload}");
        assert_eq!(rumble_to_motors(&p).unwrap(), (*large, *small), "{payload}");
        nonzero += usize::from(*large != 0 || *small != 0);
    }
    assert!(nonzero > 300, "{nonzero}");
}
