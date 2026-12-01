//! Chip, reset and task facts: the few system calls the firmware needs that are not a driver.

#![allow(unsafe_code)]

#[cfg(feature = "debug-log")]
use core::ffi::CStr;

/// `esp_reset_reason()` as the number the boot LOG prints (`reset reason <n>`).
pub fn reset_reason() -> i32 {
    // SAFETY: no preconditions.
    unsafe { esp_idf_sys::esp_reset_reason() as i32 }
}

/// Chip revision as INFO reports it: major * 100 + minor (v3.1 = 301). `esp_chip_info` is not in the
/// esp-idf-sys bindings, so the shim wraps it.
pub fn chip_revision() -> u16 {
    // SAFETY: no preconditions.
    unsafe { esp_idf_sys::shim::shim_chip_revision() }
}

/// Restart the chip. Never returns.
pub fn restart() -> ! {
    // SAFETY: no preconditions.
    unsafe { esp_idf_sys::esp_restart() }
}

/// Fill `buf` from the hardware random number generator (`esp_fill_random`); the radio is on, so the bytes are
/// true random.
pub fn fill_random(buf: &mut [u8]) {
    // SAFETY: `buf` is valid for `buf.len()` bytes.
    unsafe { esp_idf_sys::esp_fill_random(buf.as_mut_ptr().cast(), buf.len()) }
}

/// Free heap now and the lowest it has been, bytes (debug build report).
#[cfg(feature = "debug-log")]
pub fn heap() -> (u32, u32) {
    // SAFETY: no preconditions.
    unsafe {
        (
            esp_idf_sys::esp_get_free_heap_size(),
            esp_idf_sys::esp_get_minimum_free_heap_size(),
        )
    }
}

/// The FreeRTOS handle of the task named `name`, as the opaque number the allocation counter compares; 0
/// when there is none.
#[cfg(feature = "debug-log")]
pub fn task_handle(name: &CStr) -> usize {
    // SAFETY: `name` is NUL-terminated; the lookup only reads the task list.
    unsafe { esp_idf_sys::xTaskGetHandle(name.as_ptr()) as usize }
}

/// The handle of the calling task (see [`task_handle`]).
#[cfg(feature = "debug-log")]
pub fn current_task() -> usize {
    // SAFETY: no preconditions (never called from an interrupt).
    unsafe { esp_idf_sys::xTaskGetCurrentTaskHandle() as usize }
}

/// The least free stack the task named `name` ever had, in bytes; `None` when there is no such task.
#[cfg(feature = "debug-log")]
pub fn stack_high_water(name: &CStr) -> Option<u32> {
    // SAFETY: `name` is NUL-terminated; the handle comes from the lookup just made and the task is never
    // deleted (all of the firmware's tasks run for ever).
    unsafe {
        let handle = esp_idf_sys::xTaskGetHandle(name.as_ptr());
        if handle.is_null() {
            None
        } else {
            Some(esp_idf_sys::uxTaskGetStackHighWaterMark(handle))
        }
    }
}
