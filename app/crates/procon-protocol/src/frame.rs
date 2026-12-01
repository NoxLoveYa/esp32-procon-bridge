//! Frame encoding: `A5 5A | type | len | payload | crc8(type, len, payload)`.
//!
//! The fixed-size encoders return arrays so the input thread never allocates.

use crate::consts::*;
use crate::crc::{crc8, crc8_update};
use crate::error::ProtocolError;

/// CRC state after `type` and `len` of an INPUT frame; the payload CRC continues from here.
const INPUT_CRC0: u8 = crc8_update(0, &[T_INPUT, INPUT_LEN as u8]);

/// Write a frame into `out` and return its length (`payload.len() + 5`).
pub fn encode_frame(ftype: u8, payload: &[u8], out: &mut [u8]) -> Result<usize, ProtocolError> {
    let n = payload.len();
    if n > 255 {
        return Err(ProtocolError::PayloadTooLong(n));
    }
    let total = FRAME_OVERHEAD + n;
    if out.len() < total {
        return Err(ProtocolError::BufferTooSmall {
            needed: total,
            got: out.len(),
        });
    }
    out[..2].copy_from_slice(&SYNC);
    out[2] = ftype;
    out[3] = n as u8;
    out[4..4 + n].copy_from_slice(payload);
    out[4 + n] = crc8(&out[2..4 + n]);
    Ok(total)
}

/// Allocating form of [`encode_frame`], for tests and tools (not the hot path). `std` feature only.
#[cfg(feature = "std")]
pub fn encode_frame_vec(ftype: u8, payload: &[u8]) -> Result<std::vec::Vec<u8>, ProtocolError> {
    let mut out = std::vec![0u8; FRAME_OVERHEAD + payload.len()];
    let n = encode_frame(ftype, payload, &mut out)?;
    out.truncate(n);
    Ok(out)
}

/// INPUT frame for a 45-byte payload; same bytes as `encode_frame(T_INPUT, payload)`.
pub fn encode_input(payload: &[u8; INPUT_LEN]) -> [u8; INPUT_FRAME_LEN] {
    let mut f = [0u8; INPUT_FRAME_LEN];
    f[..2].copy_from_slice(&SYNC);
    f[2] = T_INPUT;
    f[3] = INPUT_LEN as u8;
    f[4..4 + INPUT_LEN].copy_from_slice(payload);
    f[4 + INPUT_LEN] = crc8_update(INPUT_CRC0, payload);
    f
}

/// [`encode_input`] for a slice; anything but 45 bytes is an error.
pub fn encode_input_slice(payload: &[u8]) -> Result<[u8; INPUT_FRAME_LEN], ProtocolError> {
    let payload: &[u8; INPUT_LEN] = payload.try_into().map_err(|_| ProtocolError::BadLength {
        what: "INPUT",
        expected: INPUT_LEN,
        got: payload.len(),
    })?;
    Ok(encode_input(payload))
}

/// PING frame; the 4-byte token (u32 LE) comes back in the PONG.
pub fn encode_ping(token: u32) -> [u8; PING_FRAME_LEN] {
    let mut f = [0u8; PING_FRAME_LEN];
    f[..2].copy_from_slice(&SYNC);
    f[2] = T_PING;
    f[3] = PING_LEN as u8;
    f[4..8].copy_from_slice(&token.to_le_bytes());
    f[8] = crc8(&f[2..8]);
    f
}

/// A PING in front of an INPUT, for one write (PROTOCOL.md: the PING goes first).
pub fn encode_ping_input(token: u32, payload: &[u8; INPUT_LEN]) -> [u8; PING_INPUT_LEN] {
    let mut f = [0u8; PING_INPUT_LEN];
    f[..PING_FRAME_LEN].copy_from_slice(&encode_ping(token));
    f[PING_FRAME_LEN..].copy_from_slice(&encode_input(payload));
    f
}

/// CONFIG payload: key (u8), value (u16 LE).
pub fn config_payload(key: u8, value: u16) -> [u8; CONFIG_LEN] {
    let v = value.to_le_bytes();
    [key, v[0], v[1]]
}

/// CONFIG frame.
pub fn encode_config(key: u8, value: u16) -> [u8; CONFIG_FRAME_LEN] {
    let mut f = [0u8; CONFIG_FRAME_LEN];
    f[..2].copy_from_slice(&SYNC);
    f[2] = T_CONFIG;
    f[3] = CONFIG_LEN as u8;
    f[4..7].copy_from_slice(&config_payload(key, value));
    f[7] = crc8(&f[2..7]);
    f
}

/// COMMAND frame (`CMD_PAIR`, `CMD_STATUS`, `CMD_INFO`).
pub fn encode_command(command: u8) -> [u8; COMMAND_FRAME_LEN] {
    let mut f = [0u8; COMMAND_FRAME_LEN];
    f[..2].copy_from_slice(&SYNC);
    f[2] = T_COMMAND;
    f[3] = 1;
    f[4] = command;
    f[5] = crc8(&f[2..5]);
    f
}
