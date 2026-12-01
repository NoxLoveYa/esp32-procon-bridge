//! The Bluedroid half of the firmware (docs/V2-DESIGN.md 3.2, 3.4, F45-F49, F54-F55, F57-F58, F60-F62, F66).
//!
//! - [`start`]: the bring-up sequence (F45-F49).
//! - [`hidd`]: the HID device callback and the `HidDevice` impl; [`gap`]: the GAP callback (F48); [`sdp`]: the
//!   Device ID record (F49); [`quirks`]: the `StackQuirks` impl over the C shim.
//! - [`ffi`]: the only file here that talks to C: the raw calls, the C callbacks and the shim wrappers.
//!
//! Every decision is the bridge core's (`procon_fw_core::bridge`); these modules only translate.

pub mod ffi;
pub mod gap;
pub mod hidd;
pub mod quirks;
pub mod sdp;
pub mod start;
