//! The UART of the PC link (F09, F10). `UartDriver` of esp-idf-hal plus the two raw calls it does not wrap
//! (RX FIFO full threshold and RX idle timeout).
//!
//! The driver must be created on the RX task: `uart_driver_install` allocates the UART interrupt on the
//! core of the calling task, and the firmware wants it on core 1 (see `link.rs`).

#![allow(unsafe_code)]

use esp_idf_hal::delay::TickType;
use esp_idf_hal::gpio::AnyIOPin;
use esp_idf_hal::uart::{config::Config, UartDriver, UART0};
use esp_idf_hal::units::Hertz;
use esp_idf_sys::{uart_set_rx_full_threshold, uart_set_rx_timeout, uart_wait_tx_done, EspError};

use crate::board;

// The board file can name another UART, but the peripheral handed in is UART0 (every board so far).
const _: () = assert!(
    board::LINK_UART == 0,
    "the link driver is written for UART0"
);

/// Settings of the link UART (8N1, no flow control).
pub struct UartSettings {
    pub baud: u32,
    /// Software RX ring, bytes.
    pub rx_buf: usize,
    /// Software TX ring, bytes.
    pub tx_buf: usize,
    /// RX FIFO full threshold, bytes.
    pub rx_full_thresh: u8,
    /// RX idle timeout, symbols.
    pub rx_timeout_symbols: u8,
}

/// The installed link UART.
pub struct Uart {
    driver: UartDriver<'static>,
}

impl Uart {
    /// Install the driver on the pins of the board file, set the receive latency, flush the input.
    pub fn install(uart: UART0<'static>, s: &UartSettings) -> Result<Self, EspError> {
        let config = Config::new()
            .baudrate(Hertz(s.baud))
            .rx_fifo_size(s.rx_buf)
            .tx_fifo_size(s.tx_buf);
        // SAFETY: the board file's two pins belong to the link and nothing else in the firmware uses them.
        let (tx, rx) = unsafe {
            (
                AnyIOPin::steal(board::LINK_TX_PIN),
                AnyIOPin::steal(board::LINK_RX_PIN),
            )
        };
        let driver = UartDriver::new(uart, tx, rx, None::<AnyIOPin>, None::<AnyIOPin>, &config)?;
        let port = driver.port();
        // Hand bytes to the RX task as soon as they arrive: a low FIFO threshold and a short idle timeout
        // instead of the driver defaults (120 bytes / 10 symbols).
        // SAFETY: the driver for `port` is installed above.
        esp_idf_sys::esp!(unsafe {
            uart_set_rx_full_threshold(port, i32::from(s.rx_full_thresh))
        })?;
        // SAFETY: as above.
        esp_idf_sys::esp!(unsafe { uart_set_rx_timeout(port, s.rx_timeout_symbols) })?;
        driver.clear_rx()?;
        Ok(Self { driver })
    }

    /// Read what is there, waiting up to `timeout_ms` for the first byte. 0 on timeout or error.
    pub fn read(&self, buf: &mut [u8], timeout_ms: u32) -> usize {
        let ticks = TickType::new_millis(u64::from(timeout_ms)).ticks();
        self.driver.read(buf, ticks).unwrap_or(0)
    }

    /// Bytes in the software RX ring.
    pub fn buffered(&self) -> usize {
        self.driver.remaining_read().unwrap_or(0)
    }

    /// Queue the whole slice for sending. `true` when the driver took every byte.
    pub fn write_all(&self, bytes: &[u8]) -> bool {
        self.driver.write(bytes).is_ok_and(|n| n == bytes.len())
    }

    /// Wait up to `timeout_ms` until everything queued has left the UART (the panic hook, before the abort).
    pub fn flush(&self, timeout_ms: u32) {
        let ticks = TickType::new_millis(u64::from(timeout_ms)).ticks();
        // SAFETY: the driver for this port is installed (`self` exists).
        let _ = unsafe { uart_wait_tx_done(self.driver.port(), ticks) };
    }
}
