//! The ESP-IDF platform layer: clock, task spawning and wake-ups, NVS, the UART driver, chip facts, the panic
//! hook. Everything that calls C (or wraps a C-backed driver) is here or in `bt/bluedroid/ffi.rs`; the rest
//! of the firmware is safe Rust over these modules (docs/V2-DESIGN.md 3.2, hot-path rule 1).

// Only the debug build counts hot-task allocations (debug_log.rs).
#[cfg(feature = "debug-log")]
pub mod alloc_count;
pub mod clock;
pub mod critical;
// Only the debug build switches log levels (debug_log.rs).
#[cfg(feature = "debug-log")]
pub mod log;
pub mod notify;
pub mod nvs_store;
pub mod panic;
pub mod system;
pub mod tasks;
pub mod uart_link;
