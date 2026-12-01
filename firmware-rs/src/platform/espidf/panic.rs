//! The panic hook (docs/V2-DESIGN.md WP13): a LOG frame `panic: <file>:<line>` to the PC, then the abort.
//!
//! The release profile is `panic = "abort"`, so a panic never unwinds into C: std runs this hook, then
//! aborts, and `CONFIG_ESP_SYSTEM_PANIC_PRINT_REBOOT` restarts the chip (no console on UART0, so nothing
//! else is printed). The frame goes out only if the TX lock is free (`link::panic_log`), then the hook waits
//! up to 20 ms for the UART to drain. The hook allocates nothing but its text buffer on the stack.

use std::fmt::Write as _;
use std::panic::{self, PanicHookInfo};

use procon_fw_core::log::LogLine;

use crate::link;

/// Install the hook. Call once, first thing in `main`.
pub fn install() {
    panic::set_hook(Box::new(report));
}

fn report(info: &PanicHookInfo<'_>) {
    let mut line = LogLine::new();
    let _ = line.write_str("panic: ");
    match info.location() {
        Some(at) => {
            let _ = write!(line, "{}:{}", at.file(), at.line());
        }
        None => {
            let _ = line.write_str("unknown location");
        }
    }
    link::panic_log(&line);
}
