//! The firmware's one `Bridge`, its task wake-ups, and the start of its tasks (docs/V2-DESIGN.md 3.6).
//!
//! The bridge core (`procon_fw_core::bridge`) is the state machine of `bt_hid.c`; this crate gives it a
//! platform ([`Esp`]) and calls it from these tasks, same cores, priorities and periods as the C firmware (D8):
//!
//! | Task | Core | Prio | Stack | File |
//! |---|---|---|---|---|
//! | `link_rx` | 1 | 6 | 6144 | `link.rs` |
//! | `bt_send` | 1 | 8 | 6144 | `send.rs` |
//! | `bt_mgr` | 1 | 4 | 8192 | `mgr.rs` |
//! | `bt_status` | 1 | 3 | 4096 | `status.rs` |
//! | `dbg_log` (debug build) | 1 | 2 | 4096 | `debug_log.rs` |
//!
//! The core, the priorities and (as in C) the three Bluetooth tasks start once, from the HID callback, when
//! the app registered (`bt::bluedroid::hidd`), before the bridge handles that event.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;
use std::thread;
use std::time::Duration;

use procon_fw_core::bridge::{Bridge, BridgeConfig};
use procon_fw_core::info::FirmwareIdentity;
use procon_protocol::INPUT_LEN;

use crate::build_info::{BUILD_DEBUG, BUILD_DIRTY, BUILD_TAG, FW_VERSION, FW_VERSION_TEXT};
use crate::platform::espidf::notify::TaskNotify;
use crate::platform::espidf::system;
use crate::platform::Esp;
use crate::tunables::TUNABLES;
use crate::{board, link, mgr, send, status};

/// What INFO says about this build.
const IDENTITY: FirmwareIdentity<'static> = FirmwareIdentity {
    implementation: procon_protocol::IMPL_RUST,
    version: FW_VERSION,
    board_id: board::BOARD_ID,
    build_tag: BUILD_TAG,
    debug_build: BUILD_DEBUG,
    dirty: BUILD_DIRTY,
    debug_commands: BUILD_DEBUG,
    status_led: board::STATUS_LED_GPIO.is_some(),
};

/// The bridge. A `LazyLock`, not a plain `static`: the chip revision INFO reports is read from the chip, so
/// the config cannot be a constant. It is built on first use, on the main task, before any other task runs.
pub static BRIDGE: LazyLock<Bridge<Esp>> = LazyLock::new(|| {
    Bridge::new(
        Esp,
        BridgeConfig {
            tunables: TUNABLES,
            identity: IDENTITY,
            version_text: FW_VERSION_TEXT,
            chip_revision: system::chip_revision(),
            debug_log: BUILD_DEBUG,
        },
    )
});

/// Wakes the send task (`System::wake_send`, the timer, INPUT).
pub static SEND_WAKE: TaskNotify = TaskNotify::new();
/// Wakes the manager task (`System::wake_mgr`).
pub static MGR_WAKE: TaskNotify = TaskNotify::new();

static TASKS_STARTED: AtomicBool = AtomicBool::new(false);

/// The link calls the bridge directly: the four events of the RX task (docs/V2-DESIGN.md F11).
impl link::Handler for Bridge<Esp> {
    fn on_input(&self, payload: &[u8; INPUT_LEN]) {
        Bridge::on_input(self, payload);
    }

    fn on_input_end(&self) {
        Bridge::on_input_end(self);
    }

    fn on_command(&self, command: u8) {
        Bridge::on_command(self, command);
    }

    fn on_config(&self, key: u8, value: u16) {
        Bridge::on_config(self, key, value);
    }
}

/// Start the manager, send and status tasks, once (the HID app registered, F49). A second call does nothing.
/// Waits (at most 100 ms) until the two waiting tasks have bound their wake-ups, so no early wake is lost; the
/// manager polls every 200 ms in any case.
pub fn start_tasks() {
    if TASKS_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let bridge: &'static Bridge<Esp> = &BRIDGE;
    // A task that cannot start (out of memory) is a LOG line, not silence: the PC sees which one is missing.
    for (name, started) in [
        ("bt_mgr", mgr::start(bridge)),
        ("bt_send", send::start(bridge)),
        ("bt_status", status::start(bridge)),
    ] {
        if let Err(e) = started {
            bridge.log(format_args!("task {name} failed to start: {e}"));
        }
    }
    for _ in 0..100 {
        if MGR_WAKE.is_bound() && SEND_WAKE.is_bound() {
            break;
        }
        thread::sleep(Duration::from_millis(1));
    }
}
