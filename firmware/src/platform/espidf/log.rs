//! `esp_log` levels (debug build): the Bluedroid trace is switched with the level of its `BT_*` tags.

#![allow(unsafe_code)]

use core::ffi::CStr;

/// The log tags of the stack's layers (`debug_log.c` of the C firmware).
pub const BT_TAGS: [&CStr; 10] = [
    c"BT_BTM",
    c"BT_L2CAP",
    c"BT_SDP",
    c"BT_HIDD",
    c"BT_HCI",
    c"BT_APPL",
    c"BT_BTIF",
    c"BT_BTC",
    c"BT_GAP",
    c"BT_SMP",
];

/// Level of one tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Warn,
    Debug,
}

/// Set the level of a tag. The master level stays INFO (sdkconfig.debug); only the stack's own tags move.
pub fn set_level(tag: &CStr, level: Level) {
    let level = match level {
        Level::Warn => esp_idf_sys::esp_log_level_t_ESP_LOG_WARN,
        Level::Debug => esp_idf_sys::esp_log_level_t_ESP_LOG_DEBUG,
    };
    // SAFETY: `tag` is NUL-terminated and the IDF copies it (esp_log_level_set stores the string).
    unsafe { esp_idf_sys::esp_log_level_set(tag.as_ptr(), level) }
}
