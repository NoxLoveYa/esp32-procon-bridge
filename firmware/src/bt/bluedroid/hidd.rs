//! The HID device layer (F31, F32, F49, F57, F58): the stack's callback and the `HidDevice` impl.
//!
//! `on_event` is the platform half of `hidd_cb` (BTC task, core 0): it answers INIT with the app registration
//! and REGISTER_APP with the class of device, SDP and the firmware's own tasks (the bridge's `RegisterApp`
//! handling needs them), then hands every event to the bridge core.
//!
//! No allocation and no formatting here: the stack's events arrive at the report rate.

use procon_fw_core::hal::{hidd_status, HandshakeRsp, HidDevice, HidEvent, StackError, Visibility};
use procon_fw_core::identity::{
    COD_MAJOR, COD_MINOR, COD_SERVICE, HID_DESC, HID_DESC_LEN, SDP_DESCRIPTION, SDP_NAME,
    SDP_PROVIDER,
};

use crate::app::{self, BRIDGE};
use crate::bt::bluedroid::{ffi, sdp};
use crate::platform::Esp;

/// The 170-byte HID descriptor, in static memory: the stack reads it in its own task (F31).
static DESCRIPTOR: [u8; HID_DESC_LEN] = HID_DESC;
const _: () = assert!(HID_DESC_LEN == 170, "the HID descriptor is 170 bytes (F31)");

/// The SDP strings: zero-padded 50-byte buffers, because Bluedroid copies 50 bytes whatever the length (F31).
static APP_NAME: [u8; 50] = SDP_NAME;
static APP_DESCRIPTION: [u8; 50] = SDP_DESCRIPTION;
static APP_PROVIDER: [u8; 50] = SDP_PROVIDER;

/// An event of the HID device layer, copied out of the stack's union (BTC task).
pub fn on_event(ev: HidEvent<'_>) {
    match ev {
        HidEvent::Init { status } if status == hidd_status::SUCCESS => {
            let _ = ffi::hid_register_app(&APP_NAME, &APP_DESCRIPTION, &APP_PROVIDER, &DESCRIPTOR);
        }
        HidEvent::RegisterApp { status } if status == hidd_status::SUCCESS => {
            // Set before scan is enabled: the controller latches the CoD when scanning starts.
            let _ = ffi::gap_set_cod(COD_SERVICE, COD_MAJOR, COD_MINOR);
            sdp::start();
            app::start_tasks();
        }
        _ => {}
    }
    BRIDGE.on_hid_event(ev);
}

fn check(code: i32) -> Result<(), StackError> {
    if code == 0 {
        Ok(())
    } else {
        Err(StackError::new(code))
    }
}

impl HidDevice for Esp {
    fn send_report(&self, id: u8, body: &[u8; 48]) -> Result<(), StackError> {
        check(ffi::hid_send_report(id, body))
    }

    fn handshake(&self, rsp: HandshakeRsp) {
        let _ = ffi::hid_report_error(matches!(rsp, HandshakeRsp::Success));
    }

    fn connect(&self, host: [u8; 6]) -> Result<(), StackError> {
        check(ffi::hid_connect(&host))
    }

    fn disconnect(&self) -> Result<(), StackError> {
        check(ffi::hid_disconnect())
    }

    fn virtual_cable_unplug(&self) -> Result<(), StackError> {
        check(ffi::hid_virtual_cable_unplug())
    }

    fn set_visibility(&self, v: Visibility) -> Result<(), StackError> {
        let (connectable, discoverable) = match v {
            Visibility::Hidden => (false, false),
            Visibility::Connectable => (true, false),
            Visibility::Discoverable => (true, true),
        };
        check(ffi::set_scan_mode(connectable, discoverable))
    }

    fn remove_all_bonds(&self) {
        ffi::gap_remove_all_bonds();
    }

    fn local_addr(&self) -> [u8; 6] {
        ffi::dev_address()
    }

    fn cod(&self) -> Option<u32> {
        ffi::gap_get_cod()
    }

    fn set_cod(&self) -> Result<(), StackError> {
        check(ffi::gap_set_cod(COD_SERVICE, COD_MAJOR, COD_MINOR))
    }
}
