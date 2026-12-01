//! Serial framing for the PC <-> ESP32 link, both directions. The contract is `docs/PROTOCOL.md`.
//! `no_std`, no allocation on the encode and decode paths; the default `std` feature only adds
//! `encode_frame_vec` and `std::error::Error`.
//!
//! Frame: `A5 5A | type | len | payload | crc8(type, len, payload)`.
//!
//! - PC side: [`FrameDecoder`] (ESP32 -> PC stream, `f64` seconds), the `encode_*` functions for
//!   INPUT, PING, CONFIG and COMMAND, [`parse_status`], [`parse_stats`], [`parse_pong`],
//!   [`parse_info`].
//! - Firmware side: [`EspParser`] (PC -> ESP32 stream, `u32` milliseconds), [`encode_frame`] for the
//!   replies, [`Stats::to_bytes`], [`encode_info`].

#![no_std]
#![forbid(unsafe_code)]

#[cfg(any(feature = "std", test))]
#[macro_use]
extern crate std;

pub mod config;
pub mod consts;
pub mod crc;
pub mod decoder;
pub mod error;
pub mod esp_parser;
pub mod frame;
pub mod info;
pub mod input;
pub mod stats;

pub use config::{key_by_id, key_by_name, Applies, ConfigKeyDef, CONFIG_KEYS};
pub use consts::*;
pub use crc::{crc8, crc8_update, CRC_TABLE};
pub use decoder::FrameDecoder;
pub use error::ProtocolError;
pub use esp_parser::{expected_len, EspParser, ParserStats};
#[cfg(feature = "std")]
pub use frame::encode_frame_vec;
pub use frame::{
    config_payload, encode_command, encode_config, encode_frame, encode_input, encode_input_slice,
    encode_ping, encode_ping_input,
};
pub use info::*;
pub use input::{pack_imu, pack_input, pack_stick, ImuSample, IMU_BYTES};
pub use stats::{parse_pong, parse_stats, parse_status, sat_u16, Stats};

// Uses `encode_frame_vec`, so it needs the `std` feature (the other test modules do not).
#[cfg(all(test, feature = "std"))]
mod tests;
