//! The platform clock: `esp_timer_get_time()`, 64 bit, and its wrapping 32-bit views of `procon-fw-core`.

#![allow(unsafe_code)]

use procon_fw_core::time::{Ms32, Us32};

/// Microseconds since boot (`esp_timer_get_time`), monotonic.
pub fn micros() -> i64 {
    // SAFETY: esp_timer_get_time has no preconditions once the IDF has booted, and is safe from any task.
    unsafe { esp_idf_sys::esp_timer_get_time() }
}

/// Microseconds since boot, truncated to 32 bits (wraps after 71 minutes; compare with `Us32::since`).
pub fn now_us() -> Us32 {
    Us32::from_micros(micros())
}

/// Milliseconds since boot, truncated to 32 bits.
pub fn now_ms() -> Ms32 {
    Ms32::from_micros(micros())
}
