//! The firmware's state machine: the decisions of the C firmware's `bt_hid.c` as a platform-independent
//! core (docs/V2-DESIGN.md D5, D8, 5.8). Port first, improve later: every rule, time and LOG text is
//! the C one, so the Rust firmware behaves as the C firmware did on a real Switch 2. `README.md` in
//! this directory maps every inventory id (F17..F81) to the function and the test that cover it.
//!
//! # Shape
//!
//! [`Bridge<P>`] owns the shared state (flags as atomics, the INPUT slot, the STATS counters, the
//! pacing stamps and the emulated controller behind critical sections). It has no thread, no timer and
//! no clock of its own. The platform's tasks call its methods; everything it does to the outside
//! world goes through the [`hal`](crate::hal) traits of `P`: the serial link, the Bluetooth stack, the
//! NVS store, the clock, restart. So the whole firmware logic runs on the host, deterministically
//! (`testkit::Sim`, `tests/sim.rs`).
//!
//! # Who calls what (the task model of design 3.6)
//!
//! | Context | Calls | Cadence |
//! |---|---|---|
//! | boot (`main`) | [`Bridge::load_settings`], [`Bridge::boot`], then, once Bluetooth is up, [`Bridge::bt_started`] | once |
//! | link RX task (core 1, prio 6) | [`Bridge::on_input`] per INPUT frame, then [`Bridge::on_input_end`] once per serial read that held one; [`Bridge::on_command`]; [`Bridge::on_config`] | per frame |
//! | send task (core 1, prio 8) | [`Bridge::send_step`] in a loop, see [`SendStep`] | wakes on [`System::wake_send`](crate::hal::System::wake_send), the timer it armed, or the bound it returned |
//! | Bluetooth task (BTC, core 0) | [`Bridge::on_hid_event`], [`Bridge::on_gap_event`], [`Bridge::run_quirk`] (the trampoline of [`StackQuirks::post`](crate::hal::StackQuirks::post)) | per event |
//! | Bluedroid HCI task (`hciT`, small stack) | [`Bridge::on_hci_result`]: queues the answer, wakes the manager (the manager prints it) | per probe answer |
//! | manager task (core 1, prio 4) | [`Bridge::mgr_poll`] | every 200 ms, or on [`System::wake_mgr`](crate::hal::System::wake_mgr) |
//! | status task (core 1, prio 3) | [`Bridge::status_tick`] | every 1000 ms |
//!
//! The platform glue that stays outside: starting the tasks (once, when the HID app registered, before
//! it calls [`Bridge::on_hid_event`] with `RegisterApp`), the timer, the notification waits, the C
//! shim, the SSP / PIN replies, the class of device and SDP set-up, and the boot sequence of the
//! controller and the stack (F45..F49).
//!
//! # Rules the platform must keep
//!
//! - Methods marked BTC in [`StackQuirks`](crate::hal::StackQuirks) run only in the Bluetooth task: call
//!   [`Bridge::on_hid_event`], [`Bridge::on_gap_event`] and [`Bridge::run_quirk`] from there.
//! - The bridge never holds a critical section across a platform call, so a platform method may call
//!   back into the bridge (a refused send may deliver its event from inside `send_report`).
//! - The manager context is the only one that writes NVS and the only one that blocks
//!   ([`System::delay_ms`](crate::hal::System::delay_ms)).
//! - After [`System::restart`](crate::hal::System::restart) returns (a simulation), the bridge stops
//!   what it was doing; the real restart never returns.

// No panic on the hot paths (docs/V2-DESIGN.md 3.7 rule 4): indexing is `get()` or an array pattern.
#![deny(clippy::indexing_slicing)]

use core::fmt::{self, Write as _};

use procon_protocol::{
    info_payload, INFO_MAX_PAYLOAD_LEN, RUMBLE_LEN, STATUS_LEN, T_INFO, T_LOG, T_RUMBLE, T_STATUS,
};

use crate::hal::Platform;
use crate::identity;
use crate::log::{boot_line, settings_line, LogLine};
use crate::pace::{Align, Backoff};
use crate::report::Pro;
use crate::rtcfg::RtCfg;
use crate::settings::Settings;
use crate::stats::BridgeStats;
use crate::stats::TxQueue;
use crate::time::{Ms32, Us32};
use crate::tunables::Tunables;
use crate::watch::{LinkWatch, WatchLimits};

macro_rules! log {
    ($bridge:expr, $($arg:tt)*) => {
        $bridge.log(format_args!($($arg)*))
    };
}

mod cmd;
mod conn;
mod events;
mod input;
mod mgr;
mod send;
mod sniff;
mod standby;
mod state;
mod status;

pub use conn::retry_delay_ms;
pub use send::SendStep;

use state::{
    Counters, Flags, HciQueue, InputSlot, MgrLocal, PaceState, Peer, Phase, ProCell, SendLocal,
    Shared,
};

/// STATUS state 0: idle (starting, failed, standby while the PC sends no INPUT, or asleep after the
/// Switch asked to disconnect).
pub const STATE_IDLE: u8 = 0;
/// STATUS state 1: discoverable, waiting to be paired.
pub const STATE_PAIRING: u8 = 1;
/// STATUS state 2: connecting to the stored Switch.
pub const STATE_CONNECTING: u8 = 2;
/// STATUS state 3: connected, the handshake runs.
pub const STATE_HANDSHAKE: u8 = 3;
/// STATUS state 4: streaming 0x30.
pub const STATE_STREAMING: u8 = 4;

/// No valid INPUT for this long gives a neutral report (`PROTO_INPUT_TIMEOUT_MS`).
pub const INPUT_TIMEOUT_MS: u32 = 100;
/// Neutral RUMBLE: motors off (PROTOCOL.md).
pub const NEUTRAL_RUMBLE: [u8; RUMBLE_LEN] = [0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40];
/// NVS key of our own BD address (6 bytes).
pub const KEY_BDADDR: &str = "bdaddr";
/// NVS key of the stored host (6 bytes).
pub const KEY_HOST: &str = "host";

/// Watchdog disconnects since the stream last ran after which the next stage restarts instead of dropping
/// the link again (`WATCH_STRIKES_BEFORE_RESTART` in `bt_hid.c`; not a tunable there either).
const WATCH_STRIKES_BEFORE_RESTART: u8 = 2;
/// Wait between the neutral RUMBLE and the restart of the watchdog, of a failed forget and of a stuck
/// HID layer (`vTaskDelay(pdMS_TO_TICKS(100))`).
const RESTART_DELAY_MS: u32 = 100;

/// What a firmware build knows about itself.
#[derive(Debug, Clone, Copy)]
pub struct BridgeConfig {
    /// Every build-time tunable (`config.h`).
    pub tunables: Tunables,
    /// INFO identity: implementation, version, board id, build tag, flags.
    pub identity: crate::info::FirmwareIdentity<'static>,
    /// The version as printed in the boot LOG line (`procon-bridge <version> boot, ...`).
    pub version_text: &'static str,
    /// Chip revision for INFO: major * 100 + minor (v3.1 = 301).
    pub chip_revision: u16,
    /// A debug build: every LOG line is prefixed `I (<ms>) app: ` (F16).
    pub debug_log: bool,
}

/// What the platform learned while it brought the controller and the stack up (F45..F47).
#[derive(Debug, Clone, Copy)]
pub struct BtUp {
    /// The controller's own BD address (`esp_bt_dev_get_address`).
    pub actual_addr: [u8; 6],
    /// The address the platform asked for (NVS `bdaddr` or the generated one).
    pub wanted_addr: [u8; 6],
    /// `esp_bt_sleep_disable()` result.
    pub sleep_err: i32,
    /// `esp_bredr_tx_power_set()` result.
    pub power_err: i32,
    /// The TX power levels read back (`esp_bredr_tx_power_get`).
    pub power_min: i32,
    pub power_max: i32,
    /// The level `+9 dBm` (`ESP_PWR_LVL_P9`), printed in the line as a reference.
    pub power_p9: i32,
    /// The auth-complete hook was installed.
    pub auth_hook: bool,
    /// Debug builds: page this host when none is stored (`PROCON_DEBUG_HOST`).
    pub debug_host: Option<[u8; 6]>,
}

/// The firmware state machine. See the module docs.
pub struct Bridge<P: Platform> {
    platform: P,
    cfg: BridgeConfig,
    settings: Settings,
    limits: WatchLimits,
    pro: ProCell,
    /// The controller's BD address once Bluetooth is up.
    bd_addr: Shared<Option<[u8; 6]>>,
    input: Shared<InputSlot>,
    counters: Shared<Counters>,
    pace: Shared<PaceState>,
    peer: Shared<Peer>,
    send: Shared<SendLocal>,
    mgr: Shared<MgrLocal>,
    /// Answers to raw HCI commands, from the stack's task to the manager (which formats the LOG line).
    hci: Shared<HciQueue>,
    f: Flags,
}

impl<P: Platform> Bridge<P> {
    /// A bridge in state 0 (idle), nothing connected. `const`, so it can be a `static`.
    pub const fn new(platform: P, cfg: BridgeConfig) -> Self {
        let defaults = RtCfg::from_tunables(&cfg.tunables);
        Self {
            platform,
            settings: Settings::new(defaults),
            limits: WatchLimits::from_tunables(&cfg.tunables),
            pro: Shared::new(None),
            bd_addr: Shared::new(None),
            input: Shared::new(InputSlot::new()),
            counters: Shared::new(Counters {
                stats: BridgeStats::new(),
                txq: TxQueue::new(),
            }),
            pace: Shared::new(PaceState {
                backoff: Backoff::new(cfg.tunables.cfg_min_gap_ms),
                last_sent: Us32::ZERO,
                prev_sent: Us32::ZERO,
            }),
            peer: Shared::new(Peer {
                host: [0; 6],
                link_addr: [0; 6],
                sniff_cleared: false,
                pm_quiet: false,
            }),
            send: Shared::new(SendLocal {
                tick: Us32::ZERO,
                phase: Phase::None,
                was_fresh: false,
                align: Align::new(),
            }),
            mgr: Shared::new(MgrLocal {
                watch: LinkWatch::new(),
                watch_epoch: 0,
                forget_deadline: 0,
                wake_giveup: 0,
                cod_rescan_at: 0,
                cod_announced: false,
                #[cfg(feature = "debug-cmds")]
                stress_next: 0,
                #[cfg(feature = "debug-cmds")]
                stress_flip: false,
            }),
            hci: Shared::new(HciQueue::new()),
            f: Flags::new(),
            cfg,
        }
    }

    // ---- accessors ----

    /// The platform, for the glue that needs the same object (and for tests).
    pub fn platform(&self) -> &P {
        &self.platform
    }

    pub fn config(&self) -> &BridgeConfig {
        &self.cfg
    }

    /// The live settings (CONFIG keys). Load them with [`Bridge::load_settings`].
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The STATUS state now (`STATE_*`).
    pub fn state(&self) -> u8 {
        self.f.state.get()
    }

    /// The HID link is up.
    pub fn is_connected(&self) -> bool {
        self.f.connected.get()
    }

    /// The 0x30 stream runs (handshake done).
    pub fn is_streaming(&self) -> bool {
        self.f.streaming.get()
    }

    /// No 0x30 goes out until the next connection (sleep, disconnect, forget, close).
    pub fn is_closing(&self) -> bool {
        self.f.closing.get()
    }

    /// Idle after a Switch sleep, waiting for a button press.
    pub fn is_asleep(&self) -> bool {
        self.f.asleep.get()
    }

    /// A host is stored.
    pub fn has_host(&self) -> bool {
        self.f.have_host.get()
    }

    /// The stored host (meaningful when [`has_host`](Self::has_host)).
    pub fn host(&self) -> [u8; 6] {
        self.peer.with(|p| p.host)
    }

    /// The effective min gap in ms (the configured one, doubled by back-off after refusals).
    pub fn effective_gap_ms(&self) -> u32 {
        self.f.gap_ms.get()
    }

    /// 0x30 reports the stack accepted since boot.
    pub fn accepted_total(&self) -> u32 {
        self.f.accepted_total.get()
    }

    /// Sniff interval of the live link in 0.625 ms slots, 0 = active.
    pub fn sniff_interval(&self) -> u32 {
        self.f.sniff_interval.get()
    }

    /// The last player-light byte the Switch set (STATUS byte 1).
    pub fn player_lights(&self) -> u8 {
        self.f.lights.get()
    }

    /// Reports are held until this time (ms): the first-report delay, a refusal, the sniff pause.
    pub fn hold_until(&self) -> Ms32 {
        Ms32::new(self.f.hold_until_ms.get())
    }

    // ---- boot ----

    /// Load the stored settings (F02). Call before the link starts: the first INPUT may arrive at once.
    pub fn load_settings(&self) {
        self.settings
            .load(|_key, nvs_key| self.platform.get_u16(nvs_key));
        let gap = self.settings.min_gap_ms();
        self.pace.with(|p| p.backoff.reset(gap));
        self.f.gap_ms.set(gap);
    }

    /// The first frames after the link is up (F04, F82, F05): neutral RUMBLE (a previous run may have
    /// left the PC's motors on), INFO, the boot LOG line, the settings LOG line.
    pub fn boot(&self) {
        self.send_neutral_rumble();
        self.send_info();
        let reason = i32::from(self.platform.reset_reason());
        self.send_log_line(&boot_line(self.cfg.version_text, reason));
        self.send_log_line(&settings_line(&self.settings.get()));
    }

    /// Bluetooth is up (F45..F47): remember our address, create the emulated controller (its SPI image
    /// is seeded from the address), load the stored host, and log the three set-up lines.
    pub fn bt_started(&self, up: &BtUp) {
        self.bd_addr.with(|a| *a = Some(up.actual_addr));
        let pro = Pro::new(up.actual_addr, &self.cfg.tunables);
        self.pro.with(|p| *p = Some(pro));

        let mut host = self.platform.get_addr(KEY_HOST);
        if host.is_none() {
            if let Some(debug_host) = up.debug_host {
                host = Some(debug_host);
                self.platform.set_addr(KEY_HOST, debug_host);
                self.platform.commit();
            }
        }
        if let Some(h) = host {
            self.peer.with(|p| p.host = h);
            self.f.have_host.set(true);
        }

        log!(
            self,
            "bt: sleep_disable 0x{:x}, tx power set 0x{:x} (levels {}..{}, +9 dBm is {})",
            up.sleep_err as u32,
            up.power_err as u32,
            up.power_min,
            up.power_max,
            up.power_p9
        );
        log!(
            self,
            "auth-complete hook {}",
            if up.auth_hook {
                "installed"
            } else {
                "NOT installed (BTM callback missing)"
            }
        );
        self.send_log_line(&crate::log::bd_addr_line(&up.actual_addr, &up.wanted_addr));
    }

    // ---- frames to the PC ----

    /// A LOG frame with the text of `args`, cut at 120 bytes (F16). The debug build prefixes
    /// `I (<ms>) app: `. Use the [`log!`] macro inside the crate; a platform calls this with
    /// `format_args!` for its own lines (`bluetooth start failed 0x..`).
    pub fn log(&self, args: fmt::Arguments<'_>) {
        let mut line = LogLine::new();
        let _ = line.write_fmt(args);
        self.send_log_line(&line);
    }

    /// A LOG frame with an already formatted line (the texts of [`crate::log`]).
    pub fn send_log_line(&self, line: &LogLine) {
        if line.is_empty() {
            return;
        }
        if self.cfg.debug_log {
            let mut stamped = LogLine::debug_stamped(self.platform.now_ms().get());
            let _ = stamped.write_str(core::str::from_utf8(line.as_bytes()).unwrap_or(""));
            self.platform.send(T_LOG, stamped.as_bytes());
        } else {
            self.platform.send(T_LOG, line.as_bytes());
        }
    }

    /// STATUS frame: state, last player-light byte (F17).
    pub fn status_push(&self) {
        let payload: [u8; STATUS_LEN] = [self.f.state.get(), self.f.lights.get()];
        self.platform.send(T_STATUS, &payload);
    }

    /// INFO frame (F82): the address is the stack's own once Bluetooth runs, else the one stored in
    /// NVS, else zeros (a very first boot; ask again with COMMAND 0x03).
    pub fn send_info(&self) -> bool {
        let addr = self.bd_addr.with(|a| *a).unwrap_or_else(|| {
            self.platform
                .get_addr(KEY_BDADDR)
                .filter(identity::bd_addr_is_valid)
                .unwrap_or([0; 6])
        });
        let info = self.cfg.identity.info(self.cfg.chip_revision, addr);
        let mut buf = [0u8; INFO_MAX_PAYLOAD_LEN];
        match info_payload(&info, &mut buf) {
            Ok(n) => buf
                .get(..n)
                .is_some_and(|payload| self.platform.send(T_INFO, payload)),
            Err(_) => false,
        }
    }

    /// Neutral RUMBLE: tell the PC to stop its motors, and forget the cached rumble so the next real
    /// rumble from the Switch is sent even when it equals the last one before the drop.
    pub(crate) fn send_neutral_rumble(&self) {
        self.platform.send(T_RUMBLE, &NEUTRAL_RUMBLE);
        self.pro.with(|p| {
            if let Some(pro) = p {
                pro.rumble_valid = false;
            }
        });
    }

    /// Bluetooth is up: [`Bridge::bt_started`] ran. A failed start never calls it.
    pub fn bt_is_up(&self) -> bool {
        self.bd_addr.with(|a| a.is_some())
    }

    /// Queue `op` for the stack's own task, or refuse while Bluetooth is not up. Before the stack is
    /// initialised there is no task to queue to: the C stack asserts in `osi_thread_post` and the firmware
    /// aborts (a CONFIG 0x04 / 0xFF or a debug command before the boot is done, or after a failed start).
    pub(crate) fn post_quirk(&self, op: crate::hal::QuirkOp) -> bool {
        self.bt_is_up() && self.platform.post(op)
    }

    fn set_state(&self, state: u8) {
        if self.f.state.swap(state) != state {
            self.status_push();
        }
    }

    fn restart(&self) {
        self.platform.restart();
    }

    /// Restart after the 100 ms the C code waits so the last LOG frames leave the UART.
    fn restart_after_delay(&self) {
        self.platform.delay_ms(RESTART_DELAY_MS);
        self.restart();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::{
        Clock, HandshakeRsp, HidDevice, HostLink, StackError, StackQuirks, Store, System,
        Visibility,
    };
    use crate::info::FirmwareIdentity;

    /// A platform that does nothing. It proves the bridge is `const`-constructible and `Sync`: the
    /// firmware keeps it in a `static` (the tasks share it).
    struct Null;

    impl Clock for Null {
        fn micros(&self) -> i64 {
            0
        }
    }
    impl HostLink for Null {
        fn send(&self, _: u8, _: &[u8]) -> bool {
            false
        }
        fn send_pong(&self, _: [u8; 4]) {}
    }
    impl Store for Null {
        fn get_u16(&self, _: &str) -> Option<u16> {
            None
        }
        fn set_u16(&self, _: &str, _: u16) -> bool {
            false
        }
        fn get_addr(&self, _: &str) -> Option<[u8; 6]> {
            None
        }
        fn set_addr(&self, _: &str, _: [u8; 6]) -> bool {
            false
        }
        fn erase(&self, _: &str) -> bool {
            false
        }
        fn commit(&self) -> bool {
            false
        }
    }
    impl HidDevice for Null {
        fn send_report(&self, _: u8, _: &[u8; 48]) -> Result<(), StackError> {
            Err(StackError::new(1))
        }
        fn handshake(&self, _: HandshakeRsp) {}
        fn connect(&self, _: [u8; 6]) -> Result<(), StackError> {
            Err(StackError::new(1))
        }
        fn disconnect(&self) -> Result<(), StackError> {
            Err(StackError::new(1))
        }
        fn virtual_cable_unplug(&self) -> Result<(), StackError> {
            Err(StackError::new(1))
        }
        fn set_visibility(&self, _: Visibility) -> Result<(), StackError> {
            Err(StackError::new(1))
        }
        fn remove_all_bonds(&self) {}
        fn local_addr(&self) -> [u8; 6] {
            [0; 6]
        }
        fn cod(&self) -> Option<u32> {
            None
        }
        fn set_cod(&self) -> Result<(), StackError> {
            Err(StackError::new(1))
        }
    }
    impl StackQuirks for Null {}
    impl System for Null {
        fn restart(&self) {}
        fn reset_reason(&self) -> u8 {
            0
        }
        fn delay_ms(&self, _: u32) {}
        fn wake_mgr(&self) {}
        fn wake_send(&self) {}
    }

    static BRIDGE: Bridge<Null> = Bridge::new(
        Null,
        BridgeConfig {
            tunables: Tunables::DEFAULT,
            identity: FirmwareIdentity::rust([0, 4, 0], "esp32-devkit", ""),
            version_text: "0.4.0",
            chip_revision: 301,
            debug_log: false,
        },
    );

    #[test]
    fn the_bridge_can_be_a_static_and_starts_idle() {
        assert_eq!(BRIDGE.state(), STATE_IDLE);
        assert!(!BRIDGE.is_connected() && !BRIDGE.is_streaming() && !BRIDGE.is_closing());
        assert!(!BRIDGE.has_host());
        assert_eq!(BRIDGE.send_step(), SendStep::Idle);
        assert_eq!(BRIDGE.effective_gap_ms(), 0, "no settings loaded yet");
        BRIDGE.load_settings();
        assert_eq!(BRIDGE.effective_gap_ms(), 6);
    }
}
