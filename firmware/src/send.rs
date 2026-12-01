//! The send task (`bt_send`, core 1, priority 8): the loop around `Bridge::send_step` (F33-F37, F36).
//!
//! The bridge decides whether a 0x30 report may go out now and, if not, how long to wait. This task only
//! waits: an `esp_timer` one-shot for the exact microsecond deadline, a task notification for everything that
//! can change the answer (an INPUT frame, a connection, a CONFIG, the timer itself), and a bound of
//! `max(gap, wait) + 20 ms` so a lost wake-up costs one pass, not the stream.
//!
//! Hot path: no allocation, no formatting, no locks of its own. The timer is created once, at the start of the
//! task, with its callback.

use std::io;
use std::thread::JoinHandle;
use std::time::Duration;

use esp_idf_svc::timer::EspTaskTimerService;
use procon_fw_core::bridge::{Bridge, SendStep};

use crate::app::SEND_WAKE;
use crate::platform::espidf::notify;
use crate::platform::espidf::tasks::{self, TaskSpec};
use crate::platform::Esp;
use crate::tunables::TUNABLES;

/// Start the task (core, priority and stack of docs/V2-DESIGN.md 3.6).
pub fn start(bridge: &'static Bridge<Esp>) -> io::Result<JoinHandle<()>> {
    let spec = TaskSpec {
        name: c"bt_send",
        stack: 6144,
        priority: u8::try_from(TUNABLES.send_task_prio).unwrap_or(8),
    };
    tasks::spawn(&spec, move || send_task(bridge))
}

fn send_task(bridge: &'static Bridge<Esp>) {
    SEND_WAKE.bind_current();
    #[cfg(feature = "debug-log")]
    crate::debug_log::mark_hot_task();

    // `esp_timer_create` once; `after` is `esp_timer_stop` + `esp_timer_start_once`, as in C. Without a timer
    // (it cannot happen on a booted IDF) the bound alone paces the loop, which is slower but never stuck.
    let timer = EspTaskTimerService::new()
        .and_then(|service| service.timer(|| SEND_WAKE.notify(notify::TIMER)))
        .ok();

    loop {
        match bridge.send_step() {
            // Not connected, or closing: sleep until a connection or a config change wakes us.
            SendStep::Idle => {
                SEND_WAKE.wait(None);
            }
            SendStep::Wait { timer_us, bound_ms } => {
                if let Some(timer) = &timer {
                    let _ = timer.after(Duration::from_micros(u64::from(timer_us)));
                }
                SEND_WAKE.wait(Some(bound_ms));
                if let Some(timer) = &timer {
                    let _ = timer.cancel();
                }
            }
            SendStep::Sent => {
                if let Some(timer) = &timer {
                    let _ = timer.cancel();
                }
            }
        }
    }
}
