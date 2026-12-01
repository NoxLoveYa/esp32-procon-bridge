//! The status task (`bt_status`, core 1, priority 3): STATUS, STATS and the link-mode line once a second
//! (F17, F18, F63), all in `Bridge::status_tick`.

use std::io;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use procon_fw_core::bridge::Bridge;

use crate::platform::espidf::tasks::{self, TaskSpec};
use crate::platform::Esp;
use crate::tunables::TUNABLES;

/// STATUS goes out this often, ms.
pub const PERIOD: Duration = Duration::from_millis(1000);

/// Start the task (core, priority and stack of docs/V2-DESIGN.md 3.6).
pub fn start(bridge: &'static Bridge<Esp>) -> io::Result<JoinHandle<()>> {
    let spec = TaskSpec {
        name: c"bt_status",
        stack: 4096,
        priority: u8::try_from(TUNABLES.status_task_prio).unwrap_or(3),
    };
    tasks::spawn(&spec, move || status_task(bridge))
}

fn status_task(bridge: &'static Bridge<Esp>) {
    loop {
        thread::sleep(PERIOD);
        bridge.status_tick();
        #[cfg(feature = "debug-log")]
        crate::debug_log::on_status_tick(bridge.is_streaming());
    }
}
