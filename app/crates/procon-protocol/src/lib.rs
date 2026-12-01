//! Serial framing for the PC <-> ESP32 link. Byte-exact port of `pc/protocol.py`; the contract is
//! `docs/PROTOCOL.md`. No I/O, no allocation on the encode and decode paths.
//!
//! Frame: `A5 5A | type | len | payload | crc8(type, len, payload)`.

#![forbid(unsafe_code)]

pub mod config;
pub mod consts;
pub mod crc;
pub mod decoder;
pub mod error;
pub mod frame;
pub mod input;
pub mod stats;

pub use config::{key_by_id, key_by_name, Applies, ConfigKeyDef, CONFIG_KEYS};
pub use consts::*;
pub use crc::{crc8, crc8_update, CRC_TABLE};
pub use decoder::FrameDecoder;
pub use error::ProtocolError;
pub use frame::{
    config_payload, encode_command, encode_config, encode_frame, encode_frame_vec, encode_input,
    encode_input_slice, encode_ping, encode_ping_input,
};
pub use input::{pack_imu, pack_input, pack_stick, ImuSample, IMU_BYTES};
pub use stats::{parse_pong, parse_stats, parse_status, Stats};

#[cfg(test)]
mod tests;
