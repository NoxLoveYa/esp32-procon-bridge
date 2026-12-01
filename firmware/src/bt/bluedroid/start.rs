//! The Bluetooth bring-up (F45-F49): the order of `bt_hid_start` in the C firmware's `bt_hid.c`, on the same
//! calls. Every step that can fail returns the ESP-IDF error code (`bluetooth start failed 0x..`).
//!
//! 1. The BD address: NVS `bdaddr` when valid (unicast), else the Nintendo OUI plus 3 random bytes, saved
//!    (`core::identity::bd_addr_policy`). The base MAC is that address minus 2 in the last byte, set before
//!    the controller starts, so the Bluetooth MAC (base + 2) is the wanted one (F45).
//! 2. Classic only: release the BLE memory, controller init and enable, no modem sleep, TX power (F46).
//! 3. Bluedroid init and enable, then the auth-complete hook of the shim (F47, F54).
//! 4. `Bridge::bt_started` (the stored host, the three set-up LOG lines), then the GAP callback, the name, SSP
//!    "Just Works" (F48), and the HID device init, which continues in `hidd::on_event`: INIT, REGISTER_APP,
//!    then pairing or reconnecting (F49).

use core::ffi::CStr;

use procon_fw_core::bridge::{BtUp, KEY_BDADDR};
use procon_fw_core::identity::{base_mac, bd_addr_policy, DEVICE_NAME};

use crate::app::BRIDGE;
use crate::bt::bluedroid::ffi;
use crate::build_info::DEBUG_HOST;
use crate::platform::espidf::{nvs_store, system};
use crate::tunables::TUNABLES;

/// The device name for `esp_bt_gap_set_device_name`; the text is `identity::DEVICE_NAME`.
const DEVICE_NAME_C: &CStr = c"Pro Controller";
const _: () = assert!(same_bytes(DEVICE_NAME.as_bytes(), DEVICE_NAME_C.to_bytes()));

const fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

fn check(code: i32) -> Result<(), i32> {
    if code == 0 {
        Ok(())
    } else {
        Err(code)
    }
}

/// Bring Bluetooth up. On success the HID device layer continues on its own (BTC task); the error is the
/// ESP-IDF code of the step that failed.
pub fn start() -> Result<(), i32> {
    // F45: our BD address, then the base MAC (the Bluetooth MAC is the base + 2 in the last byte).
    let choice = bd_addr_policy(nvs_store::get_addr(KEY_BDADDR), || {
        let mut random = [0u8; 3];
        system::fill_random(&mut random);
        random
    });
    if choice.save {
        nvs_store::set_addr_checked(KEY_BDADDR, choice.addr)?;
    }
    let wanted = choice.addr;
    check(ffi::base_mac_set(&base_mac(&wanted)))?;

    // F46: Classic only; no modem sleep (also off in sdkconfig); maximum BR/EDR TX power before any RF.
    check(ffi::controller_release_ble_memory())?;
    check(ffi::controller_init())?;
    check(ffi::controller_enable_classic())?;
    let sleep_err = ffi::sleep_disable();
    let power_err = ffi::tx_power_set(TUNABLES.bt_tx_power_min, TUNABLES.bt_tx_power_max);

    // F47: Bluedroid, then the hook (BTM is up once `esp_bluedroid_enable` returns: it waits for BTA DM).
    check(ffi::bluedroid_init())?;
    check(ffi::bluedroid_enable())?;
    let auth_hook = ffi::install_auth_complete_hook();
    #[cfg(feature = "debug-log")]
    crate::debug_log::mark_btc_hot();

    let (power_min, power_max) = ffi::tx_power_get();
    BRIDGE.bt_started(&BtUp {
        actual_addr: ffi::dev_address(),
        wanted_addr: wanted,
        sleep_err,
        power_err,
        power_min,
        power_max,
        power_p9: ffi::tx_power_p9(),
        auth_hook,
        debug_host: DEBUG_HOST,
    });

    // F48: GAP callback, name, Secure Simple Pairing without input or output ("Just Works").
    check(ffi::gap_register_callback())?;
    let _ = ffi::gap_set_device_name(DEVICE_NAME_C);
    let _ = ffi::gap_set_io_cap_none();

    // F49: continues in `hidd::on_event`: INIT, REGISTER_APP, then pairing or reconnecting.
    check(ffi::hid_register_callback())?;
    check(ffi::hid_init())
}
