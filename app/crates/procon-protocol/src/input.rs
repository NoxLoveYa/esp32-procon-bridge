//! INPUT payload packing (PROTOCOL.md 0x10).

use crate::consts::INPUT_LEN;

/// Bytes of the 3 IMU samples in an INPUT payload.
pub const IMU_BYTES: usize = 36;

/// One IMU sample: `ax, ay, az, gx, gy, gz`, Switch units and axes.
pub type ImuSample = [i16; 6];

/// Switch 12-bit stick packing: x, y each clamped to 0..4095, center 2048, up = larger y.
pub fn pack_stick(x: i32, y: i32) -> [u8; 3] {
    let x = x.clamp(0, 4095) as u32;
    let y = y.clamp(0, 4095) as u32;
    [
        (x & 0xFF) as u8,
        (((x >> 8) & 0x0F) | ((y & 0x0F) << 4)) as u8,
        ((y >> 4) & 0xFF) as u8,
    ]
}

/// 36 IMU bytes: 3 samples as int16 LE, oldest first.
pub fn pack_imu(imu: &[ImuSample; 3]) -> [u8; IMU_BYTES] {
    let mut out = [0u8; IMU_BYTES];
    for (i, v) in imu.iter().flatten().enumerate() {
        out[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
    }
    out
}

/// INPUT payload (45 bytes): buttons, left stick, right stick, IMU.
pub fn pack_input(
    buttons: [u8; 3],
    left: (i32, i32),
    right: (i32, i32),
    imu: &[ImuSample; 3],
) -> [u8; INPUT_LEN] {
    let mut out = [0u8; INPUT_LEN];
    out[..3].copy_from_slice(&buttons);
    out[3..6].copy_from_slice(&pack_stick(left.0, left.1));
    out[6..9].copy_from_slice(&pack_stick(right.0, right.1));
    out[9..].copy_from_slice(&pack_imu(imu));
    out
}
