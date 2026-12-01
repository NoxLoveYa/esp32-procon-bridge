//! Protocol constants (docs/PROTOCOL.md).

/// Frame start: `A5 5A`.
pub const SYNC: [u8; 2] = [0xA5, 0x5A];
/// UART speed of the ESP32 link (8N1, no flow control).
pub const BAUD: u32 = 921_600;

pub const T_INPUT: u8 = 0x10;
pub const T_COMMAND: u8 = 0x11;
pub const T_PING: u8 = 0x12;
pub const T_CONFIG: u8 = 0x13;
pub const T_RUMBLE: u8 = 0x20;
pub const T_STATUS: u8 = 0x21;
pub const T_LOG: u8 = 0x22;
pub const T_STATS: u8 = 0x23;
pub const T_PONG: u8 = 0x24;
/// INFO (protocol revision 2): board, version and implementation of the firmware.
pub const T_INFO: u8 = 0x25;

/// Protocol revision this crate implements (docs/PROTOCOL.md "Revision history").
pub const PROTOCOL_REVISION: u8 = 2;

/// COMMAND 0x01: forget the stored Switch and enter pairing.
pub const CMD_PAIR: u8 = 0x01;
/// COMMAND 0x02: request a STATUS frame now.
pub const CMD_STATUS: u8 = 0x02;
/// COMMAND 0x03 (revision 2): send an INFO frame now.
pub const CMD_INFO: u8 = 0x03;

pub const INPUT_LEN: usize = 45;
pub const PING_LEN: usize = 4;
pub const CONFIG_LEN: usize = 3;
/// COMMAND payload (the firmware parser accepts exactly this).
pub const COMMAND_LEN: usize = 1;
pub const RUMBLE_LEN: usize = 8;
pub const STATUS_LEN: usize = 2;
pub const STATS_LEN: usize = 26;
pub const PONG_LEN: usize = 8;

/// Bytes around a payload: sync (2), type, len, crc.
pub const FRAME_OVERHEAD: usize = 5;
/// Largest frame: 255 payload bytes.
pub const MAX_FRAME_LEN: usize = FRAME_OVERHEAD + 255;
pub const INPUT_FRAME_LEN: usize = FRAME_OVERHEAD + INPUT_LEN;
pub const PING_FRAME_LEN: usize = FRAME_OVERHEAD + PING_LEN;
pub const CONFIG_FRAME_LEN: usize = FRAME_OVERHEAD + CONFIG_LEN;
pub const COMMAND_FRAME_LEN: usize = FRAME_OVERHEAD + COMMAND_LEN;
/// A PING written in front of an INPUT in one write.
pub const PING_INPUT_LEN: usize = PING_FRAME_LEN + INPUT_FRAME_LEN;

/// CONFIG keys (PROTOCOL.md 0x13).
pub const CFG_GAP: u8 = 0x01;
pub const CFG_MODE: u8 = 0x02;
pub const CFG_GYRO: u8 = 0x03;
pub const CFG_SNIFF: u8 = 0x04;
/// Every key back to its `config.h` default (value ignored).
pub const CFG_RESET: u8 = 0xFF;

pub const STATE_PAIRING: u8 = 1;
pub const STATE_STREAMING: u8 = 4;

/// Names of the STATUS states, indexed by state.
pub const STATUS_NAMES: [&str; 5] = [
    "idle",
    "pairing",
    "connecting",
    "connected (handshake)",
    "streaming",
];

/// A partial frame that sits this long without new bytes is treated as garbage (seconds).
pub const STALE_SECONDS: f64 = 0.05;
/// The same limit in milliseconds, for the firmware parser (`PROTOCOL.md`: 50 ms).
pub const STALL_MS: u32 = 50;

/// Name of a STATUS state, `None` for a value the protocol does not define.
pub fn status_name(state: u8) -> Option<&'static str> {
    STATUS_NAMES.get(usize::from(state)).copied()
}
