//! The serial link to the PC (docs/PROTOCOL.md, V2-DESIGN F09-F16): the RX task with the resyncing parser,
//! and the TX side (`send`, which `HostLink` uses for RUMBLE, STATUS, STATS, LOG and INFO; PONG; the panic frame).
//! The frames the bridge sends are built by the bridge core; this file only owns the wire.
//!
//! Port of the C firmware's `link.c`:
//!
//! - The UART driver is installed from the RX task (core 1), so its interrupt lands on core 1. `start`
//!   waits up to `link_init_timeout_ms` for it (F10).
//! - RX loop: block for one byte (10 ms), then take what is buffered without waiting, feed the parser,
//!   call `on_input_end` once if the read held an INPUT, tick the stall timer (F11, F12).
//! - Every `link_bad_report_period_ms`, only when non-zero: `link: dropped ...` (F13).
//! - TX: one mutex around one static frame buffer (F14). The RX side never takes it.
//! - PONG is answered from the RX task the moment the PING is parsed, reading the clock with the TX lock
//!   held, before the INPUT wake-up of the same read (F15).
//! - LOG is cut at 120 bytes; the debug build prefixes `I (<ms>) app: ` (F16).

use std::fmt::{self, Write as _};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};
use std::time::Duration;

use esp_idf_hal::uart::UART0;
use procon_fw_core::log::{link_dropped_line, LogLine};
use procon_protocol::{
    encode_frame, EspParser, ParserStats, INPUT_LEN, MAX_FRAME_LEN, PING_LEN, PONG_LEN, T_COMMAND,
    T_CONFIG, T_INPUT, T_LOG, T_PING, T_PONG,
};

use crate::board;
use crate::build_info::BUILD_DEBUG;
use crate::platform::espidf::clock;
use crate::platform::espidf::tasks::{self, TaskSpec};
use crate::platform::espidf::uart_link::{Uart, UartSettings};
use crate::tunables::TUNABLES;

/// What the link calls when a frame arrives. All four run on the RX task: they must not block.
pub trait Handler: Sync {
    /// An INPUT frame, already CRC-checked. Store and time-stamp it; the consumer is woken by
    /// [`Handler::on_input_end`], after the whole read was handled.
    fn on_input(&self, payload: &[u8; INPUT_LEN]);
    /// Once after a read in which at least one INPUT frame was passed to [`Handler::on_input`].
    fn on_input_end(&self);
    fn on_command(&self, command: u8);
    fn on_config(&self, key: u8, value: u16);
}

/// Why `start` failed. The C firmware ignored it too (with no UART there is nothing to report on), so the
/// variants carry no detail.
#[derive(Debug)]
pub enum LinkError {
    /// The RX task could not be created.
    Spawn,
    /// The RX task did not report within the init timeout.
    Timeout,
    /// The UART driver could not be installed.
    Uart,
}
/// The installed driver, set by the RX task. Reading and writing are independent in the driver.
static UART: OnceLock<Uart> = OnceLock::new();
/// The one TX frame buffer; holding the lock is holding the TX side.
static TX_FRAME: Mutex<[u8; MAX_FRAME_LEN]> = Mutex::new([0; MAX_FRAME_LEN]);

fn lock_tx() -> MutexGuard<'static, [u8; MAX_FRAME_LEN]> {
    // A poisoned lock only means a task panicked while sending: the buffer holds no invariant.
    TX_FRAME.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Start the RX task and wait for it to install the UART driver.
pub fn start(uart: UART0<'static>, handler: &'static dyn Handler) -> Result<(), LinkError> {
    let (init_tx, init_rx) = sync_channel::<bool>(1);
    let spec = TaskSpec {
        name: c"link_rx",
        stack: 6144,
        priority: u8::try_from(TUNABLES.rx_task_prio).unwrap_or(6),
    };
    tasks::spawn(&spec, move || rx_task(uart, handler, &init_tx)).map_err(|_| LinkError::Spawn)?;
    let timeout = Duration::from_millis(u64::from(TUNABLES.link_init_timeout_ms));
    match init_rx.recv_timeout(timeout) {
        Ok(true) => Ok(()),
        Ok(false) => Err(LinkError::Uart),
        Err(_) => Err(LinkError::Timeout),
    }
}

/// Send one frame. `false` when the link is not up or the UART refused the whole frame.
pub fn send(ftype: u8, payload: &[u8]) -> bool {
    let Some(uart) = UART.get() else {
        return false;
    };
    let mut frame = lock_tx();
    match encode_frame(ftype, payload, &mut *frame) {
        Ok(n) => frame.get(..n).is_some_and(|bytes| uart.write_all(bytes)),
        Err(_) => false,
    }
}

/// PONG: the PING token, then our clock. The clock is read once the TX lock is held, as late as possible,
/// so the PC's round-trip estimate does not include a wait for a LOG frame in progress.
pub fn send_pong(token: [u8; PING_LEN]) {
    let Some(uart) = UART.get() else {
        return;
    };
    let mut frame = lock_tx();
    let us = clock::now_us().get().to_le_bytes();
    let mut payload = [0u8; PONG_LEN];
    for (dst, src) in payload.iter_mut().zip(token.iter().chain(us.iter())) {
        *dst = *src;
    }
    if let Ok(n) = encode_frame(T_PONG, &payload, &mut *frame) {
        if let Some(bytes) = frame.get(..n) {
            uart.write_all(bytes);
        }
    }
}

/// A LOG frame with the text of `line` (at most 120 bytes). The debug build stamps the line like the
/// stack's own log lines (`I (<ms>) app: `), so the two interleave in order; the stamp counts against the
/// 120 bytes, as `link_logf` did.
pub fn log_line(line: &LogLine) {
    if UART.get().is_none() || line.is_empty() {
        return;
    }
    if BUILD_DEBUG {
        let mut stamped = LogLine::debug_stamped(clock::now_ms().get());
        let _ = stamped.write_str(core::str::from_utf8(line.as_bytes()).unwrap_or(""));
        send(T_LOG, stamped.as_bytes());
    } else {
        send(T_LOG, line.as_bytes());
    }
}

/// The panic hook's LOG frame (`panic: <file>:<line>`): sent only when the TX lock is free (the panicking
/// task may hold it, and waiting for it would hang the abort), then wait a moment for the UART to drain. Not
/// stamped, not formatted again: `line` is final.
pub fn panic_log(line: &LogLine) {
    let Some(uart) = UART.get() else {
        return;
    };
    let mut frame = match TX_FRAME.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    if let Ok(n) = encode_frame(T_LOG, line.as_bytes(), &mut *frame) {
        if let Some(bytes) = frame.get(..n) {
            uart.write_all(bytes);
        }
    }
    uart.flush(20);
}

/// A LOG frame with the text of `args`, cut at 120 bytes. Use the [`link_log!`] macro.
pub fn log(args: fmt::Arguments<'_>) {
    let mut line = LogLine::new();
    let _ = line.write_fmt(args);
    log_line(&line);
}

/// `link_log!("settings: gap={}", gap)`: a LOG frame, like the C firmware's `link_logf`.
#[macro_export]
macro_rules! link_log {
    ($($arg:tt)*) => {
        $crate::link::log(format_args!($($arg)*))
    };
}

fn rx_task(uart: UART0<'static>, handler: &'static dyn Handler, init: &SyncSender<bool>) {
    #[cfg(feature = "debug-log")]
    crate::debug_log::mark_hot_task();
    let settings = UartSettings {
        baud: board::LINK_BAUD,
        rx_buf: TUNABLES.uart_rx_buf as usize,
        tx_buf: TUNABLES.uart_tx_buf as usize,
        rx_full_thresh: u8::try_from(TUNABLES.uart_rx_full_thresh).unwrap_or(16),
        rx_timeout_symbols: u8::try_from(TUNABLES.uart_rx_timeout_symbols).unwrap_or(2),
    };
    let installed = match Uart::install(uart, &settings) {
        Ok(installed) => installed,
        Err(_) => {
            let _ = init.send(false);
            return;
        }
    };
    let uart = UART.get_or_init(|| installed);
    let _ = init.send(true);
    rx_loop(uart, handler);
}

fn rx_loop(uart: &'static Uart, handler: &'static dyn Handler) {
    let mut parser = EspParser::new();
    let mut buf = [0u8; 128];
    let mut last_report_ms = clock::now_ms();
    let mut reported = ParserStats::default();
    let period = TUNABLES.link_bad_report_period_ms;

    loop {
        // `read` waits for the full length, so block for one byte only, then take what is already buffered
        // without waiting: no added latency on a short INPUT frame.
        let mut n = buf.get_mut(..1).map_or(0, |first| uart.read(first, 10));
        if n > 0 {
            let avail = uart.buffered().min(buf.len() - 1);
            if let Some(rest) = buf.get_mut(1..=avail) {
                n += uart.read(rest, 0);
            }
        }
        let now = clock::now_ms();
        if let Some(data) = buf.get(..n).filter(|d| !d.is_empty()) {
            let mut input_seen = false;
            parser.feed(data, now.get(), |ftype, payload| match ftype {
                T_INPUT => {
                    if let Ok(p) = <&[u8; INPUT_LEN]>::try_from(payload) {
                        handler.on_input(p);
                        input_seen = true;
                    }
                }
                T_COMMAND => {
                    if let Some(&command) = payload.first() {
                        handler.on_command(command);
                    }
                }
                T_PING => {
                    if let Ok(token) = <[u8; PING_LEN]>::try_from(payload) {
                        send_pong(token); // before any INPUT wake-up of this read
                    }
                }
                T_CONFIG => {
                    if let [key, lo, hi] = payload {
                        handler.on_config(*key, u16::from_le_bytes([*lo, *hi]));
                    }
                }
                _ => {} // the parser only passes the types above
            });
            if input_seen {
                handler.on_input_end(); // every PING of this read is answered
            }
        }
        parser.tick(now.get());

        // Bad frames are dropped silently; a short summary goes to the PC at most every period.
        if now.wrapping_since(last_report_ms) >= period {
            last_report_ms = now;
            let s = parser.stats();
            let crc = s.bad_crc.wrapping_sub(reported.bad_crc);
            let hdr = s.bad_header.wrapping_sub(reported.bad_header);
            let stall = s.stalled.wrapping_sub(reported.stalled);
            if crc != 0 || hdr != 0 || stall != 0 {
                log_line(&link_dropped_line(crc, hdr, stall));
            }
            reported = s;
        }
    }
}
