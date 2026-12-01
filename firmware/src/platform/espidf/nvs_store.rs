//! NVS access, namespace `procon` (docs/V2-DESIGN.md C4, F01, F45, F50, F79).
//!
//! Keys that must survive the C-to-Rust switch: `bdaddr` and `host` (6-byte blobs), `c_gap`, `c_mode`,
//! `c_gyro`, `c_sniff` (u16). Bluedroid's own bond storage is in the same partition, managed by the IDF.
//!
//! [`init`] is `nvs_flash_init` plus, on `NO_FREE_PAGES` or `NEW_VERSION_FOUND`, `nvs_flash_erase` and
//! `nvs_flash_init` again: exactly the C boot (`EspDefaultNvsPartition::take()`, esp-idf-svc 0.54.2 `nvs.rs`).
//! The partition handle is kept for the life of the firmware, so the IDF never de-initialises NVS under
//! Bluedroid.
//!
//! Every operation is the C one: `nvs_open`, one `nvs_set_*` / `nvs_get_*` / `nvs_erase_key`, `nvs_commit`
//! (writes), `nvs_close` (the C firmware's `bt_hid.c` `nvs_get6` / `nvs_set6` / `nvs_erase_key_safe`, and
//! `settings.c`). Writes are slow (flash): the bridge calls them from the manager task only.

#![allow(unsafe_code)]

use core::ffi::{c_char, c_void};
use std::sync::OnceLock;

use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_sys::{
    esp_err_t, nvs_handle_t, nvs_open_mode_t_NVS_READONLY, nvs_open_mode_t_NVS_READWRITE, EspError,
    ESP_ERR_NVS_NOT_FOUND, ESP_OK,
};

/// The NVS namespace of the firmware.
const NAMESPACE: &core::ffi::CStr = c"procon";
/// NVS limits keys to 15 characters (plus the NUL).
const KEY_MAX: usize = 15;

static PARTITION: OnceLock<EspDefaultNvsPartition> = OnceLock::new();

/// Initialise NVS (F01). The error is the ESP-IDF error code, for `nvs init failed 0x..`.
pub fn init() -> Result<(), EspError> {
    let partition = EspDefaultNvsPartition::take()?;
    let _ = PARTITION.set(partition);
    Ok(())
}

/// A NUL-terminated copy of `key` on the stack. `None` for a key NVS would refuse.
fn key_buf(key: &str) -> Option<[u8; KEY_MAX + 1]> {
    let bytes = key.as_bytes();
    if bytes.len() > KEY_MAX || bytes.contains(&0) {
        return None;
    }
    let mut buf = [0u8; KEY_MAX + 1];
    buf.get_mut(..bytes.len())?.copy_from_slice(bytes);
    Some(buf)
}

/// An open handle of the namespace, closed on drop.
struct Handle(nvs_handle_t);

impl Handle {
    fn open(write: bool) -> Result<Self, esp_err_t> {
        let mode = if write {
            nvs_open_mode_t_NVS_READWRITE
        } else {
            nvs_open_mode_t_NVS_READONLY
        };
        let mut handle: nvs_handle_t = 0;
        // SAFETY: the namespace is NUL-terminated and `handle` is valid for the call.
        let err = unsafe { esp_idf_sys::nvs_open(NAMESPACE.as_ptr(), mode, &mut handle) };
        if err == ESP_OK {
            Ok(Self(handle))
        } else {
            Err(err)
        }
    }

    fn commit(&self) -> esp_err_t {
        // SAFETY: the handle is open.
        unsafe { esp_idf_sys::nvs_commit(self.0) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `open` and is closed once.
        unsafe { esp_idf_sys::nvs_close(self.0) }
    }
}

/// A u16 key; `None` when it is absent or the namespace does not exist yet.
pub fn get_u16(key: &str) -> Option<u16> {
    let key = key_buf(key)?;
    let handle = Handle::open(false).ok()?;
    let mut value = 0u16;
    // SAFETY: the handle is open, the key is NUL-terminated, `value` is valid for the call.
    let err =
        unsafe { esp_idf_sys::nvs_get_u16(handle.0, key.as_ptr().cast::<c_char>(), &mut value) };
    (err == ESP_OK).then_some(value)
}

/// Set a u16 key and commit. `true` when it worked.
pub fn set_u16(key: &str, value: u16) -> bool {
    let Some(key) = key_buf(key) else {
        return false;
    };
    let Ok(handle) = Handle::open(true) else {
        return false;
    };
    // SAFETY: the handle is open and the key is NUL-terminated.
    let err = unsafe { esp_idf_sys::nvs_set_u16(handle.0, key.as_ptr().cast::<c_char>(), value) };
    err == ESP_OK && handle.commit() == ESP_OK
}

/// A 6-byte blob (`bdaddr`, `host`); `None` when it is absent or not 6 bytes long.
pub fn get_addr(key: &str) -> Option<[u8; 6]> {
    let key = key_buf(key)?;
    let handle = Handle::open(false).ok()?;
    let mut out = [0u8; 6];
    let mut len = out.len();
    // SAFETY: the handle is open, the key is NUL-terminated, `out` is valid for `len` bytes.
    let err = unsafe {
        esp_idf_sys::nvs_get_blob(
            handle.0,
            key.as_ptr().cast::<c_char>(),
            out.as_mut_ptr().cast::<c_void>(),
            &mut len,
        )
    };
    (err == ESP_OK && len == out.len()).then_some(out)
}

/// Set a 6-byte blob and commit. The error is the ESP-IDF code (`load_or_create_bd_addr` returned it).
pub fn set_addr_checked(key: &str, value: [u8; 6]) -> Result<(), esp_err_t> {
    let key = key_buf(key).ok_or(esp_idf_sys::ESP_ERR_NVS_INVALID_NAME)?;
    let handle = Handle::open(true)?;
    // SAFETY: the handle is open, the key is NUL-terminated, `value` is valid for 6 bytes.
    let err = unsafe {
        esp_idf_sys::nvs_set_blob(
            handle.0,
            key.as_ptr().cast::<c_char>(),
            value.as_ptr().cast::<c_void>(),
            value.len(),
        )
    };
    if err != ESP_OK {
        return Err(err);
    }
    match handle.commit() {
        ESP_OK => Ok(()),
        err => Err(err),
    }
}

/// Erase a key and commit; a key that is not there is not an error. `true` when it worked.
pub fn erase(key: &str) -> bool {
    let Some(key) = key_buf(key) else {
        return false;
    };
    let Ok(handle) = Handle::open(true) else {
        return false;
    };
    // SAFETY: the handle is open and the key is NUL-terminated.
    let err = unsafe { esp_idf_sys::nvs_erase_key(handle.0, key.as_ptr().cast::<c_char>()) };
    (err == ESP_OK || err == ESP_ERR_NVS_NOT_FOUND) && handle.commit() == ESP_OK
}
