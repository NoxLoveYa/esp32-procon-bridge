//! The GAP callback (F48): pairing confirmations are answered here, the rest goes to the bridge.
//!
//! Registered by `start` (`esp_bt_gap_register_callback`); the device name `Pro Controller`, SSP with IO
//! capability "none" and the PIN reply `0000` are the C firmware's (`bt_hid.c` `gap_cb`, `bt_hid_start`).

use crate::app::BRIDGE;
use crate::bt::bluedroid::ffi::{self, GapRaw};

/// The legacy-pairing fallback PIN.
const PIN: &[u8; 4] = b"0000";

/// A GAP event, copied out of the stack's union (BTC task).
pub fn on_event(ev: GapRaw) {
    match ev {
        // Just Works / numeric comparison: accept.
        GapRaw::Confirm(addr) => ffi::ssp_confirm_reply(&addr, true),
        GapRaw::PinRequest(addr) => ffi::pin_reply(&addr, true, PIN),
        GapRaw::Bridge(event) => BRIDGE.on_gap_event(event),
    }
}
