//! Board definitions of the bridge: `boards/<id>/board.toml` and the partition table next to it
//! (design: `docs/V2-DESIGN.md` section 5, contributor guide: `docs/BOARDS.md`).
//!
//! A board is data. This crate defines the [schema](Board), validates every rule of the design
//! (one sentence per failure), knows which chip families can work at all ([`chips`]: only the
//! original ESP32 has Bluetooth Classic), matches a detected chip to boards, and carries the
//! registry inside the app ([`Registry::embedded`]).
//!
//! Users:
//!
//! - CI: `cargo run -p procon-boards --example boards -- check ../boards` and `... -- matrix ../boards`.
//! - The firmware build script reads one board with [`Board::load`].
//! - The app: [`Registry::embedded`], [`Registry::classify`], [`Board::check_device`],
//!   [`Registry::usb_bridges`], and the per-board layout (`Board::flash`, [`Board::partitions`],
//!   [`Board::protected_regions`]).

#![forbid(unsafe_code)]

pub mod chips;
pub mod error;
pub mod partitions;
pub mod registry;
pub mod schema;
pub mod validate;

pub use chips::{ChipInfo, DeviceFacts, Radio, CHIPS};
pub use error::{BoardError, BoardErrors, Rule};
pub use partitions::{Partition, Region};
pub use registry::{
    Candidate, Env, Matrix, MatrixEntry, Registry, Rejection, RejectionKind, UsbCandidate, Verdict,
};
pub use schema::{
    Board, Chip, Firmware, Flash, FlashFreq, FlashMode, FlashSize, Link, Notes, Pins, ResetMode,
    Status, StatusLed, Usb, UsbBridge, SCHEMA_VERSION,
};
pub use validate::{id_is_valid, TEMPLATE_ID};

#[cfg(test)]
mod tests;
