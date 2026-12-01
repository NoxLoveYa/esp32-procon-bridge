//! Spawning the firmware's tasks as `std` threads with the FreeRTOS settings of the C firmware
//! (docs/V2-DESIGN.md 3.6): name, stack, priority, core. Safe code over esp-idf-hal.

use std::ffi::CStr;
use std::io;
use std::thread::{Builder, JoinHandle};

use esp_idf_hal::cpu::Core;
use esp_idf_hal::task::thread::ThreadSpawnConfiguration;
use esp_idf_sys::EspError;

use crate::tunables::TUNABLES;

/// How a task is created.
pub struct TaskSpec {
    pub name: &'static CStr,
    pub stack: usize,
    pub priority: u8,
}

/// The core of the firmware's own tasks (`PROCON_TASK_CORE`): core 0 runs the Bluetooth stack and the
/// `esp_timer` task, so everything of ours goes to core 1 and radio work never delays the UART or send path.
pub fn task_core() -> Core {
    if TUNABLES.task_core == 0 {
        Core::Core0
    } else {
        Core::Core1
    }
}

fn io_error(e: EspError) -> io::Error {
    io::Error::other(e)
}

/// Start `body` as a FreeRTOS task pinned to the task core. The spawn configuration is restored to the
/// default afterwards, so a later `std::thread::spawn` is not affected.
pub fn spawn<F>(spec: &TaskSpec, body: F) -> io::Result<JoinHandle<()>>
where
    F: FnOnce() + Send + 'static,
{
    ThreadSpawnConfiguration {
        name: Some(spec.name),
        stack_size: spec.stack,
        priority: spec.priority,
        pin_to_core: Some(task_core()),
        ..Default::default()
    }
    .set()
    .map_err(io_error)?;
    let handle = Builder::new().stack_size(spec.stack).spawn(body);
    ThreadSpawnConfiguration::default()
        .set()
        .map_err(io_error)?;
    handle
}
