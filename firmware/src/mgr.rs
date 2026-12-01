//! The manager task (`bt_mgr`, core 1, priority 4): everything slow or blocking (F50-F52, F62, F65, F67-F69,
//! F72-F75, F79). NVS writes, connect attempts, forgetting the host, the wake and give-up of an idle
//! firmware, the CoD and sniff enforcers and the stuck-link watchdog all live in `Bridge::mgr_poll`; this task
//! calls it every 200 ms, or at once when something wakes it (`System::wake_mgr`).

use std::io;
use std::thread::JoinHandle;

use procon_fw_core::bridge::Bridge;

use crate::app::MGR_WAKE;
use crate::platform::espidf::tasks::{self, TaskSpec};
use crate::platform::Esp;
use crate::tunables::TUNABLES;

/// The period of the manager when nothing wakes it, ms.
const PERIOD_MS: u32 = 200;

/// Start the task (core, priority and stack of docs/V2-DESIGN.md 3.6).
pub fn start(bridge: &'static Bridge<Esp>) -> io::Result<JoinHandle<()>> {
    let spec = TaskSpec {
        name: c"bt_mgr",
        stack: 8192,
        priority: u8::try_from(TUNABLES.mgr_task_prio).unwrap_or(4),
    };
    tasks::spawn(&spec, move || mgr_task(bridge))
}

fn mgr_task(bridge: &'static Bridge<Esp>) {
    MGR_WAKE.bind_current();
    loop {
        MGR_WAKE.wait(Some(PERIOD_MS));
        bridge.mgr_poll();
    }
}
