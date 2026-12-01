//! The Device ID record (F49): PID/VID of a Nintendo Pro Controller, version 0x0001, primary, USB source,
//! profile 0x0103. Created from the SDP callback once the SDP layer is up (`bt_hid.c` `sdp_cb`).

use procon_fw_core::identity::{DI_PROFILE_VERSION, DI_VERSION, USB_PID, USB_VID};

use crate::bt::bluedroid::ffi::{self, SdpEvent};
use crate::link_log;

/// Start the SDP layer: register the callback, then `esp_sdp_init` (its INIT event creates the record).
pub fn start() {
    ffi::sdp_register_and_init();
}

/// An SDP event (BTC task).
pub fn on_event(ev: SdpEvent) {
    match ev {
        // ESP_SDP_SUCCESS = 0.
        SdpEvent::Init { status: 0 } => {
            let _ = ffi::sdp_create_dip_record(
                USB_VID,
                USB_PID,
                DI_VERSION,
                i32::from(DI_PROFILE_VERSION),
            );
        }
        SdpEvent::Init { status } => link_log!("sdp init failed {status} (no Device ID record)"),
        SdpEvent::RecordCreated { status } if status != 0 => {
            link_log!("sdp DI record failed {status}");
        }
        SdpEvent::RecordCreated { .. } => {}
    }
}
