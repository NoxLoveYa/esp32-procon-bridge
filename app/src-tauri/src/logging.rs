//! Logging: `tracing` to a daily file in `%LOCALAPPDATA%\dev.proconbridge.app\logs\` (`procon-bridge.<date>.log`,
//! the last 7 files kept). The supervisor logs state changes, device choices, CONFIG replies, errors and every ESP32
//! LOG line (targets `bridge` and `esp32`); espflash's `log` output comes through `tracing-log`. Nothing logs per
//! report. The 500-line ring the Log panel reads lives in `bridge-core` (`get_log`).

use std::path::Path;
use std::sync::Mutex;

use tracing::Level;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::Layer;

/// The writer thread's guard: dropping it flushes what is still queued, so it is dropped by `flush` at exit.
static GUARD: Mutex<Option<WorkerGuard>> = Mutex::new(None);

/// Log files are named `procon-bridge.<date>.log`; this many days are kept.
const KEEP_FILES: usize = 7;

/// Start logging to `dir`. On failure the app goes on without a file (the error comes back for `eprintln`).
pub fn init(dir: &Path) -> Result<(), String> {
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("procon-bridge")
        .filename_suffix("log")
        .max_log_files(KEEP_FILES)
        .build(dir)
        .map_err(|e| format!("cannot open the log file in {}: {e}", dir.display()))?;
    let (writer, guard) = tracing_appender::non_blocking(appender);

    // Our own targets at info; anything else (tauri, wry, hyper...) only when it warns.
    let filter = Targets::new()
        .with_default(Level::WARN)
        .with_target("bridge", Level::INFO)
        .with_target("esp32", Level::INFO)
        .with_target("bridge_core", Level::INFO)
        .with_target("firmware_flash", Level::INFO)
        .with_target("espflash", Level::INFO)
        .with_target("procon_bridge", Level::INFO)
        .with_target("app", Level::INFO);
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(false)
                .with_filter(filter),
        )
        .try_init()
        .map_err(|e| format!("cannot start logging: {e}"))?;

    // A panic on any thread goes to the file too, then to the default hook.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(target: "app", "panic: {info}");
        previous(info);
    }));

    *GUARD.lock().unwrap_or_else(|e| e.into_inner()) = Some(guard);
    Ok(())
}

/// Write out what is queued (the last lines of a run are the interesting ones). Call once, at exit.
pub fn flush() {
    drop(GUARD.lock().unwrap_or_else(|e| e.into_inner()).take());
}
