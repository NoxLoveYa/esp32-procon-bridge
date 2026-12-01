//! Debug build only: a counting `#[global_allocator]` (docs/V2-DESIGN.md 3.7 rule 1).
//!
//! It counts the allocations made while the calling task is one of the hot tasks (`link_rx`, `bt_send` and the
//! Bluedroid BTC task, where every callback runs). The debug build logs the count with the stack high-water
//! marks; H17 expects it not to grow during streaming. Everything else allocates as the system allocator
//! does. A hot task registers itself with [`mark_current_hot`], the BTC task by its handle.

#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use crate::platform::espidf::system;

/// Room for the hot tasks: `link_rx`, `bt_send`, the BTC task, and one spare.
const HOT_SLOTS: usize = 4;

static HOT: [AtomicUsize; HOT_SLOTS] = [const { AtomicUsize::new(0) }; HOT_SLOTS];
static HOT_ALLOCS: AtomicU32 = AtomicU32::new(0);

/// The system allocator plus the count.
pub struct Counting;

fn is_hot() -> bool {
    let me = system::current_task();
    me != 0 && HOT.iter().any(|slot| slot.load(Ordering::Relaxed) == me)
}

fn count() {
    if is_hot() {
        HOT_ALLOCS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Register the task with this FreeRTOS handle as hot (0 is ignored).
pub fn mark_hot(handle: usize) {
    if handle == 0 {
        return;
    }
    for slot in &HOT {
        match slot.compare_exchange(0, handle, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return,
            Err(existing) if existing == handle => return,
            Err(_) => {}
        }
    }
}

/// Register the calling task as hot.
pub fn mark_current_hot() {
    mark_hot(system::current_task());
}

/// Allocations made on hot tasks since boot (wraps).
pub fn hot_allocs() -> u32 {
    HOT_ALLOCS.load(Ordering::Relaxed)
}

// SAFETY: every method forwards to `System` with the same arguments; the count has no effect on the memory.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller upholds the contract of `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller upholds the contract of `GlobalAlloc::dealloc`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller upholds the contract of `GlobalAlloc::alloc_zeroed`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count();
        // SAFETY: the caller upholds the contract of `GlobalAlloc::realloc`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}
