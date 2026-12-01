//! The global `critical-section` of the firmware: one FreeRTOS spinlock with interrupts masked (the C firmware's
//! `portENTER_CRITICAL`), not esp-idf-hal's recursive mutex.
//!
//! Every shared structure of the bridge (`procon-fw-core` `Shared<T>`) sits behind this one lock, and a send pass
//! takes it a dozen times. The mutex costs about 10 us per round trip on the dual-core IDF (measured: 165 us of the
//! send pass before the stack call, against 65 us for the whole wait of the C firmware), a spinlock a fraction of a
//! microsecond. The sections only copy at most 48 bytes (the core never calls the stack, NVS or the UART inside
//! one), as the C firmware's `s_in_lock` / `s_pace_lock` sections do. Nesting is allowed (the IDF counts it).

#![allow(unsafe_code)]

use core::cell::UnsafeCell;

use esp_idf_sys::{portMUX_FREE_VAL, portMUX_NO_TIMEOUT, portMUX_TYPE};

struct Lock(UnsafeCell<portMUX_TYPE>);

// SAFETY: the spinlock is only ever touched through the IDF's own enter/exit functions, which are made for
// concurrent use from both cores.
unsafe impl Sync for Lock {}

static LOCK: Lock = Lock(UnsafeCell::new(portMUX_TYPE {
    owner: portMUX_FREE_VAL,
    count: 0,
}));

struct EspCriticalSection;

critical_section::set_impl!(EspCriticalSection);

// SAFETY: `acquire` and `release` are the IDF's SMP critical section on one static spinlock: interrupts are
// masked on the calling core and the other core spins, nesting is counted by the IDF. Sections do not block.
unsafe impl critical_section::Impl for EspCriticalSection {
    unsafe fn acquire() {
        // SAFETY: `LOCK` is a valid, static spinlock; no timeout means it waits until it gets it.
        unsafe { esp_idf_sys::xPortEnterCriticalTimeout(LOCK.0.get(), portMUX_NO_TIMEOUT) };
    }

    unsafe fn release(_token: ()) {
        // SAFETY: paired with the `acquire` above on the same core and task.
        unsafe { esp_idf_sys::vPortExitCritical(LOCK.0.get()) };
    }
}
