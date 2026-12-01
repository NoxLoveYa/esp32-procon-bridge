//! Switch HD-rumble decode: the RUMBLE frame payload -> motor values for the PlayStation pad. Port of
//! the rumble half of the Python reference's `convert.py`. The amplitude maths use `powf` and `round_ties_even`; the golden
//! file `tests/golden/rumble.json` pins every amplitude to the bit.

use thiserror::Error;

const LOW_AMP: [f64; 16] = [
    0.0, 0.007843, 0.011823, 0.014061, 0.016720, 0.019885, 0.023648, 0.028123, 0.033442, 0.039771,
    0.047296, 0.056246, 0.066886, 0.079542, 0.094592, 0.112491,
];

/// A RUMBLE payload that is not 8 bytes (Python raises `ValueError`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("rumble payload must be 8 bytes, got {0}")]
pub struct RumbleLenError(pub usize);

/// Encoded HD-rumble amplitude 0..127 -> linear amplitude (dekuNukem rumble_data_table.md).
///
/// The Switch's amplitude byte is `code * 2`. Above code 31 the amplitude is `2^(code/32) / 8.7`, for
/// 16..31 it is `2^(code/16) / 17`, below that a lookup table. Code 100 is 1.0; values above are unsafe
/// for the Joy-Con and clipped. Codes outside 0..127 are clamped.
pub fn amp_from_code(code: i32) -> f64 {
    let code = code.clamp(0, 127);
    // `black_box`: with a constant base LLVM rewrites `pow(2, x)` to `exp2(x)`, whose last bit can differ
    // from the C `pow` that Python's `2 ** x` calls. The golden file pins every amplitude to the bit.
    let two = std::hint::black_box(2.0f64);
    let amp = if code < 16 {
        LOW_AMP[code as usize]
    } else if code < 32 {
        two.powf(f64::from(code) / 16.0) / 17.0
    } else {
        two.powf(f64::from(code) / 32.0) / 8.7
    };
    amp.min(1.0)
}

/// 4 HD-rumble bytes of one actuator -> amplitude 0..1 (max of both bands).
///
/// Byte 0 = HF freq low, byte 1 = HF amp (even) | HF freq bit 8, byte 2 = LF freq | 0x80 when the low
/// band amp code is odd, byte 3 = LF amp = 0x40 + code // 2. Neutral `00 01 40 40` decodes to 0.
pub fn decode_actuator(b: &[u8; 4]) -> f64 {
    let hf_code = i32::from((b[1] & 0xFE) >> 1);
    let lf_code = (i32::from(b[3]) - 0x40).max(0) * 2 + i32::from(b[2] >> 7);
    amp_from_code(hf_code).max(amp_from_code(lf_code))
}

/// RUMBLE frame payload (left 4 bytes, right 4 bytes) -> (left, right) amplitude 0..1.
pub fn decode_rumble(payload: &[u8]) -> Result<(f64, f64), RumbleLenError> {
    let Ok(p) = <&[u8; 8]>::try_from(payload) else {
        return Err(RumbleLenError(payload.len()));
    };
    Ok((
        decode_actuator(&[p[0], p[1], p[2], p[3]]),
        decode_actuator(&[p[4], p[5], p[6], p[7]]),
    ))
}

/// `(large motor, small motor)` 0..255 for the PlayStation pad. The left actuator drives the large (low
/// frequency) motor, the right one the small motor.
pub fn rumble_to_motors(payload: &[u8]) -> Result<(u8, u8), RumbleLenError> {
    let (left, right) = decode_rumble(payload)?;
    Ok((
        (left * 255.0).round_ties_even() as u8,
        (right * 255.0).round_ties_even() as u8,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encode like dekuNukem's example: hf_amp = code*2, lf_amp = 0x40 + code//2 (+0x80 if odd).
    fn actuator(hf_code: u8, lf_code: u8) -> [u8; 4] {
        [
            0x00,
            (hf_code * 2) | 0x01,
            0x40 | if lf_code & 1 == 1 { 0x80 } else { 0 },
            0x40 + lf_code / 2,
        ]
    }

    fn pair(l: [u8; 4], r: [u8; 4]) -> [u8; 8] {
        let mut p = [0u8; 8];
        p[..4].copy_from_slice(&l);
        p[4..].copy_from_slice(&r);
        p
    }

    const OFF: [u8; 4] = [0x00, 0x01, 0x40, 0x40];

    fn near(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn neutral_rumble_is_zero() {
        let p = pair(OFF, OFF);
        assert_eq!(decode_rumble(&p).unwrap(), (0.0, 0.0));
        assert_eq!(rumble_to_motors(&p).unwrap(), (0, 0));
    }

    #[test]
    fn rumble_amplitude_table_points() {
        // (HA byte, expected amplitude) pairs from rumble_data_table.md
        for (ha, amp) in [
            (0x02, 0.007843),
            (0x1E, 0.112491),
            (0x20, 0.117471),
            (0x40, 0.229908),
            (0x80, 0.459817),
            (0x88, 0.501433),
            (0xC0, 0.919633),
            (0xC8, 1.002867f64),
        ] {
            let got = amp_from_code(ha / 2);
            assert!(near(got, amp.min(1.0), 0.004), "{ha:#x}: {got}");
        }
    }

    #[test]
    fn rumble_decode_both_bands_and_sides() {
        let left_hf = [0xA8, 0x88 | 0x01, 0x40, 0x40]; // HF amp 0x88 -> 0.50
        let (left, right) = decode_rumble(&pair(left_hf, OFF)).unwrap();
        assert!(near(left, 0.50, 0.01) && right == 0.0);
        let lf_full = [0x00, 0x01, 0x40, 0x40 + 50]; // LF amp code 100 -> 1.0
        let (left, right) = decode_rumble(&pair(OFF, lf_full)).unwrap();
        assert!(left == 0.0 && near(right, 1.0, 0.01));
        assert_eq!(rumble_to_motors(&pair(OFF, lf_full)).unwrap(), (0, 255));
        let odd = [0x00, 0x01, 0x40 | 0x80, 0x40 + 13]; // LF code 27 -> 0.19 (example 0x804d)
        assert!(near(
            decode_rumble(&pair(odd, OFF)).unwrap().0,
            0.1898,
            0.002
        ));
    }

    #[test]
    fn rumble_roundtrip_with_helper() {
        for code in [0u8, 5, 16, 31, 32, 64, 100] {
            let a = actuator(code, 0);
            assert!(near(
                decode_rumble(&pair(a, a)).unwrap().0,
                amp_from_code(i32::from(code)),
                1e-12
            ));
            let b = actuator(0, code);
            assert!(near(
                decode_rumble(&pair(b, b)).unwrap().1,
                amp_from_code(i32::from(code)),
                1e-12
            ));
        }
    }

    #[test]
    fn rumble_wrong_length() {
        assert_eq!(decode_rumble(&[0; 7]), Err(RumbleLenError(7)));
        assert_eq!(rumble_to_motors(&[0; 9]), Err(RumbleLenError(9)));
        assert_eq!(decode_rumble(&[]), Err(RumbleLenError(0)));
    }

    #[test]
    fn codes_outside_the_range_clamp_and_amplitude_never_exceeds_one() {
        assert_eq!(amp_from_code(-5), 0.0);
        assert_eq!(amp_from_code(500), amp_from_code(127));
        assert!((0..=127).all(|c| amp_from_code(c) <= 1.0));
        assert_eq!(amp_from_code(127), 1.0);
    }
}
