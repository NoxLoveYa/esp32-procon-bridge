//! FreeRTOS task notifications: how the send and manager tasks sleep and are woken (docs/V2-DESIGN.md 3.6).
//!
//! The C firmware used `xTaskNotify(..., eSetBits)` + `xTaskNotifyWait` for the send task and
//! `xTaskNotifyGive` + `ulTaskNotifyTake` for the manager. Both are one bit mask here: every wake re-evaluates
//! the whole state, so the bits carry no meaning (D8, same coalescing).
//!
//! A [`TaskNotify`] is a `static`. The waiting task binds itself once at its start (`bind_current`); until
//! then a wake is a no-op, like the C `if (s_send_task)` guards. Waking costs one `xTaskGenericNotify`, no
//! allocation, and is safe from any task (and from the `esp_timer` task).

#![allow(unsafe_code)]

use core::ffi::c_void;
use core::num::NonZeroU32;
use core::sync::atomic::{AtomicPtr, Ordering};

use esp_idf_hal::delay::{TickType, BLOCK};
use esp_idf_sys::TaskHandle_t;

/// A bit the waiter treats as "look again". The value is irrelevant; it must not be 0.
pub const WAKE: NonZeroU32 = NonZeroU32::MIN;
/// A bit for the one-shot timer of the send task (kept apart from [`WAKE`] for readability in traces).
pub const TIMER: NonZeroU32 = NonZeroU32::new(1 << 1).unwrap();

/// One task's notification slot.
pub struct TaskNotify {
    task: AtomicPtr<c_void>,
}

impl TaskNotify {
    pub const fn new() -> Self {
        Self {
            task: AtomicPtr::new(core::ptr::null_mut()),
        }
    }

    /// The calling task becomes the one this slot wakes. Call it first thing in the task body.
    pub fn bind_current(&self) {
        // SAFETY: no preconditions; the handle of the running task is valid for as long as the task lives,
        // and the task never ends (a slot is bound by a task whose loop does not return).
        let handle = unsafe { esp_idf_sys::xTaskGetCurrentTaskHandle() };
        self.task.store(handle.cast::<c_void>(), Ordering::Release);
    }

    /// `true` once the waiting task has bound itself.
    pub fn is_bound(&self) -> bool {
        !self.task.load(Ordering::Acquire).is_null()
    }

    /// Wake the waiting task (set `bits`). A no-op until [`bind_current`](Self::bind_current) ran.
    pub fn notify(&self, bits: NonZeroU32) {
        let task = self.task.load(Ordering::Acquire);
        if task.is_null() {
            return;
        }
        // SAFETY: `task` is the handle of a task that bound itself and never ends (see `bind_current`).
        unsafe {
            esp_idf_hal::task::notify(
                task.cast::<esp_idf_sys::tskTaskControlBlock>() as TaskHandle_t,
                bits,
            );
        }
    }

    /// Block the calling (bound) task until a notification, or `timeout_ms` (`None`: for ever). Clears every
    /// bit on return. `0` = the wait timed out.
    pub fn wait(&self, timeout_ms: Option<u32>) -> u32 {
        let ticks = timeout_ms.map_or(BLOCK, |ms| TickType::new_millis(u64::from(ms)).ticks());
        esp_idf_hal::task::wait_notification(ticks).map_or(0, NonZeroU32::get)
    }
}

impl Default for TaskNotify {
    fn default() -> Self {
        Self::new()
    }
}
