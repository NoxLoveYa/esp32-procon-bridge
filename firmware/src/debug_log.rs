//! Debug build only (feature `debug-log`, V2-DESIGN F80, 3.7, 3.9): the `esp_log` output, which carries the
//! Bluedroid trace of every layer, goes into the shim's ring buffer; the `dbg_log` task drains it into LOG
//! frames (PROTOCOL.md 0x22), so the PC bridge prints it. Port of the C firmware's `debug_log.c`; the `vprintf`
//! hook itself is C (`components/procon_bt_shim/debug_hook.c`, D4).
//!
//! The trace levels (`BT_*` tags DEBUG at boot, on a link drop and on the watchdog, WARN 2.4 s into
//! streaming) are switched by the bridge through `System::trace`, which calls [`trace`].
//!
//! The rest is what the Rust firmware adds for hardware item H17:
//!
//! - a counting `#[global_allocator]` (`platform::espidf::alloc_count`) that counts allocations made on the hot
//!   tasks (`link_rx`, `bt_send`, the BTC task), and
//! - the stack high-water mark of every task, logged 10 s into streaming and every 60 s after that
//!   (`stack hw: ...`, `hot allocs: ...`).

use core::sync::atomic::{AtomicU32, Ordering};

use procon_protocol::T_LOG;

use crate::bt::bluedroid::ffi;
use crate::link;
use crate::link_log;
use crate::platform::espidf::alloc_count::{self, Counting};
use crate::platform::espidf::log::{set_level, Level, BT_TAGS};
use crate::platform::espidf::system;
use crate::platform::espidf::tasks::{self, TaskSpec};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Between the logging tasks and the drain task.
const RING_BYTES: usize = 12288;

/// The first stack report comes this many seconds into streaming; then one every [`REPORT_EVERY_S`].
const FIRST_REPORT_S: u32 = 10;
const REPORT_EVERY_S: u32 = 60;

/// Whole seconds the stream has been running (0 when it is not), counted by the status task.
static STREAMING_SECS: AtomicU32 = AtomicU32::new(0);
/// The hot-task allocation count at the last report, for the difference.
static LAST_HOT_ALLOCS: AtomicU32 = AtomicU32::new(0);

/// The stack's trace on (DEBUG, the connection set-up) or off (WARN, while streaming: full rate floods the
/// ring with one trace per report).
pub fn trace(on: bool) {
    let level = if on { Level::Debug } else { Level::Warn };
    for tag in BT_TAGS {
        set_level(tag, level);
    }
}

/// Register the calling task as a hot one for the allocation count.
pub fn mark_hot_task() {
    alloc_count::mark_current_hot();
}

/// Register the Bluedroid BTC task, where every stack callback runs, as a hot one. Call after Bluedroid init.
pub fn mark_btc_hot() {
    alloc_count::mark_hot(system::task_handle(c"BTC_TASK"));
}

/// Install the hook, start the drain task and switch the trace on. Call after `link::start`.
pub fn start() {
    if !ffi::debug_log_start(RING_BYTES) {
        return;
    }
    let spec = TaskSpec {
        name: c"dbg_log",
        stack: 4096,
        priority: 2,
    };
    if tasks::spawn(&spec, drain).is_err() {
        return;
    }
    trace(true);
}

/// Called by the status task every second: counts the seconds of streaming and logs the stack report 10 s
/// in, then every 60 s.
pub fn on_status_tick(streaming: bool) {
    if !streaming {
        STREAMING_SECS.store(0, Ordering::Relaxed);
        return;
    }
    let secs = STREAMING_SECS
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_add(1);
    if secs == FIRST_REPORT_S
        || (secs > FIRST_REPORT_S && (secs - FIRST_REPORT_S).is_multiple_of(REPORT_EVERY_S))
    {
        report(secs);
    }
}

/// `stack hw`: the least free stack bytes each task ever had (H17 wants more than 1 KB on every task);
/// `hot allocs`: allocations on the hot tasks, in total and since the last report (H17 wants none).
fn report(secs: u32) {
    const GROUPS: [&[&core::ffi::CStr]; 2] = [
        &[c"link_rx", c"bt_send", c"bt_mgr", c"bt_status", c"dbg_log"],
        // The Bluedroid tasks: BTC runs the stack callbacks and the bridge's quirks, BTU the upper stack, and
        // `hciT` (2560 bytes, the smallest) the HCI callbacks, which only queue their result now.
        &[c"BTC_TASK", c"BTU_TASK", c"hciT", c"esp_timer", c"main"],
    ];
    for group in GROUPS {
        let mut line = procon_fw_core::log::LogLine::new();
        let _ = core::fmt::Write::write_str(&mut line, "stack hw:");
        for name in group {
            let _ = match system::stack_high_water(name) {
                Some(bytes) => core::fmt::Write::write_fmt(
                    &mut line,
                    format_args!(" {} {bytes}", name.to_str().unwrap_or("?")),
                ),
                None => core::fmt::Write::write_fmt(
                    &mut line,
                    format_args!(" {} -", name.to_str().unwrap_or("?")),
                ),
            };
        }
        link::log_line(&line);
    }
    let total = alloc_count::hot_allocs();
    let before = LAST_HOT_ALLOCS.swap(total, Ordering::Relaxed);
    let (free, min_free) = system::heap();
    link_log!(
        "hot allocs: {total} (+{}), {secs} s streaming, heap {free} free {min_free} min, intr cut {}",
        total.wrapping_sub(before),
        ffi::INTR_TRUNCATED.load(Ordering::Relaxed)
    );
}

fn drain() {
    let mut reported = 0u32;
    loop {
        ffi::debug_log_receive(500, |line| {
            link::send(T_LOG, line);
        });
        let dropped = ffi::debug_log_dropped();
        if dropped != reported {
            link_log!(
                "dbg: {} log lines dropped (ring full)",
                dropped.wrapping_sub(reported)
            );
            reported = dropped;
        }
    }
}
