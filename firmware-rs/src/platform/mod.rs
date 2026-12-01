//! The platform the bridge core runs on: [`Esp`], one zero-sized type that implements the `hal` traits of
//! `procon-fw-core` (docs/V2-DESIGN.md 5.8) over ESP-IDF.
//!
//! - `Clock`, `Store` and `System` are here, over `espidf::{clock, nvs_store, system, notify}`.
//! - `HostLink` is here, over `link` (the UART).
//! - `HidDevice` is `bt::bluedroid::hidd`, `StackQuirks` is `bt::bluedroid::quirks`.
//!
//! The calls into C live in `espidf/*`; this file is plain Rust over them.

pub mod espidf;

use procon_fw_core::hal::{Clock, HostLink, Store, System};

use crate::link;
use crate::platform::espidf::{clock, nvs_store, system};

/// The ESP32 platform. Stateless: the state is in statics (the UART, NVS, the task wake-ups).
pub struct Esp;

impl Clock for Esp {
    fn micros(&self) -> i64 {
        clock::micros()
    }
}

impl HostLink for Esp {
    fn send(&self, ftype: u8, payload: &[u8]) -> bool {
        link::send(ftype, payload)
    }

    fn send_pong(&self, token: [u8; 4]) {
        link::send_pong(token);
    }
}

impl Store for Esp {
    fn get_u16(&self, key: &str) -> Option<u16> {
        nvs_store::get_u16(key)
    }

    fn set_u16(&self, key: &str, value: u16) -> bool {
        nvs_store::set_u16(key, value)
    }

    fn get_addr(&self, key: &str) -> Option<[u8; 6]> {
        nvs_store::get_addr(key)
    }

    fn set_addr(&self, key: &str, value: [u8; 6]) -> bool {
        nvs_store::set_addr_checked(key, value).is_ok()
    }

    fn erase(&self, key: &str) -> bool {
        nvs_store::erase(key)
    }

    /// Every write above already committed, as in the C firmware (`nvs_commit` before `nvs_close`).
    fn commit(&self) -> bool {
        true
    }
}

impl System for Esp {
    fn restart(&self) {
        system::restart()
    }

    fn reset_reason(&self) -> u8 {
        system::reset_reason() as u8
    }

    fn delay_ms(&self, ms: u32) {
        std::thread::sleep(std::time::Duration::from_millis(u64::from(ms)));
    }

    fn wake_mgr(&self) {
        crate::app::MGR_WAKE.notify(espidf::notify::WAKE);
    }

    fn wake_send(&self) {
        crate::app::SEND_WAKE.notify(espidf::notify::WAKE);
    }

    #[cfg(feature = "debug-log")]
    fn trace(&self, on: bool) {
        crate::debug_log::trace(on);
    }
}
