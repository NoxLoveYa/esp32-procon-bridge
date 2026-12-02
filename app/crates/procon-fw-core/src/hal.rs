//! What the bridge needs from a platform (docs/V2-DESIGN.md 5.8). The bridge decides; the platform does.
//!
//! A platform (the ESP32 firmware, a Pico W port, the host simulation of [`crate::testkit`])
//! implements these traits; [`Platform`] bundles them, and [`Bridge`](crate::bridge::Bridge) is generic
//! over it. Every method takes `&self` and may be called from any of the firmware's tasks, so an
//! implementation is `Sync` where the platform has threads; the bridge never holds a lock of its own
//! across a call into these traits (the C rule "no lock across a stack call", `bt_hid.c:599`).
//!
//! Deviations from the sketch of the design, each for a reason the C code forces (see
//! `bridge/README.md`):
//!
//! - [`Clock::micros`] is the 64-bit microsecond clock: the C code compares `esp_timer_get_time()` in 64
//!   bits (input freshness, the hold wait); [`Clock::now_us`] and [`Clock::now_ms`] derive the wrapping
//!   32-bit values from it.
//! - [`HidDevice::set_visibility`] returns a result (the C logs a failed `set_scan_mode`), and
//!   [`HidDevice::handshake`], [`HidDevice::cod`] and [`HidDevice::set_cod`] cover the calls the C
//!   makes from `hidd_cb` and the manager task.
//! - [`StackQuirks`] is not one `run(op)`. Each method is one stack operation, as in `bt_btc.h`, so the
//!   decisions and the LOG lines around them stay in the core; [`StackQuirks::post`] is `bt_btc_run`
//!   and the operations it carries are [`QuirkOp`].
//! - [`System::restart`] returns (the real one never does) so a simulation can record it, and
//!   [`System`] also carries the blocking delay, the two task wake-ups and the debug trace switch.

use crate::time::{Ms32, Us32};

/// A stack call that failed. `code` is the stack's own error number (`esp_err_t`), 0 never.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackError {
    pub code: i32,
}

impl StackError {
    pub const fn new(code: i32) -> Self {
        Self { code }
    }
}

/// The platform clock.
pub trait Clock {
    /// Microseconds since boot (`esp_timer_get_time`). Monotonic.
    fn micros(&self) -> i64;

    /// The same, truncated to 32 bits.
    fn now_us(&self) -> Us32 {
        Us32::from_micros(self.micros())
    }

    /// Milliseconds since boot, truncated to 32 bits.
    fn now_ms(&self) -> Ms32 {
        Ms32::from_micros(self.micros())
    }
}

/// The framed serial link to the PC (PROTOCOL.md). Thread-safe, never blocks for long.
pub trait HostLink {
    /// Send one frame of type `ftype` (`procon_protocol::T_*`). `false` when the link is not up or
    /// refused the whole frame. LOG, STATUS, STATS, RUMBLE and INFO frames go through here.
    fn send(&self, ftype: u8, payload: &[u8]) -> bool;

    /// PONG for a PING token, reading the clock with the TX lock held (F15). Called by the link's RX
    /// task, not by the bridge; listed here so a platform has one place for it.
    fn send_pong(&self, token: [u8; 4]);
}

/// Persistent storage: NVS namespace `procon` (F45, F50, F79). Keys: `bdaddr`, `host` (6 bytes),
/// `c_gap` `c_mode` `c_gyro` `c_sniff` (u16).
pub trait Store {
    fn get_u16(&self, key: &str) -> Option<u16>;
    fn set_u16(&self, key: &str, value: u16) -> bool;
    fn get_addr(&self, key: &str) -> Option<[u8; 6]>;
    fn set_addr(&self, key: &str, value: [u8; 6]) -> bool;
    /// Erase a key; a key that is not there is not an error.
    fn erase(&self, key: &str) -> bool;
    /// Make the writes since the last commit durable.
    fn commit(&self) -> bool;
}

/// The scan modes of F53.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// Not connectable, not discoverable: the link is up (`ESP_BT_NON_CONNECTABLE`).
    Hidden,
    /// Connectable (the console may page us), not discoverable: connecting, asleep.
    Connectable,
    /// Connectable and GENERAL discoverable: pairing. Never "limited": the controller keeps one
    /// inquiry access code (see `bt_hid.c` `enter_pairing`).
    Discoverable,
}

/// `esp_hidd_report_type_t` values of the stack events (`ESP_HIDD_REPORT_TYPE_*`).
pub mod report_type {
    pub const OTHER: u8 = 0;
    pub const INPUT: u8 = 1;
    pub const OUTPUT: u8 = 2;
    pub const FEATURE: u8 = 3;
}

/// `esp_hidd_status_t` values (`ESP_HIDD_*`). The firmware's `bt/bluedroid/ffi.rs` asserts at compile time
/// that each equals the binding's.
pub mod hidd_status {
    pub const SUCCESS: i32 = 0;
    pub const ERROR: i32 = 1;
    pub const NO_RES: i32 = 2;
    pub const BUSY: i32 = 3;
}

/// The answer to a GET_REPORT / SET_REPORT the HID device layer sends back
/// (`esp_bt_hid_device_report_error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandshakeRsp {
    /// `ESP_HID_PAR_HANDSHAKE_RSP_SUCCESS`.
    Success,
    /// `ESP_HID_PAR_HANDSHAKE_RSP_ERR_INVALID_REP_ID`.
    InvalidReportId,
}

/// The Classic HID device role of one Bluetooth stack.
pub trait HidDevice {
    /// Hand an input report (`id` 0x30 or 0x21, 48-byte body without the id) to the stack
    /// (`esp_bt_hid_device_send_report`, interrupt channel). `Ok` = queued; the stack reports the
    /// outcome later as [`HidEvent::SendReport`].
    fn send_report(&self, id: u8, body: &[u8; 48]) -> Result<(), StackError>;
    /// Answer a GET_REPORT or SET_REPORT.
    fn handshake(&self, rsp: HandshakeRsp);
    /// Open the connection to the stored host (the stack pages it). The outcome arrives as
    /// [`HidEvent::Open`].
    fn connect(&self, host: [u8; 6]) -> Result<(), StackError>;
    /// Close the HID connection; [`HidEvent::Close`] follows.
    fn disconnect(&self) -> Result<(), StackError>;
    /// Send a virtual-cable unplug to the host; [`HidEvent::VcUnplug`] follows.
    fn virtual_cable_unplug(&self) -> Result<(), StackError>;
    fn set_visibility(&self, v: Visibility) -> Result<(), StackError>;
    /// Delete every pairing key (`esp_bt_gap_remove_bond_device` for each bonded device).
    fn remove_all_bonds(&self);
    /// The controller's own address, most significant byte first.
    fn local_addr(&self) -> [u8; 6];
    /// The class of device the stack holds, as `service << 13 | major << 8 | minor << 2 | reserved`
    /// (`esp_bt_gap_get_cod`); `None` when the call fails.
    fn cod(&self) -> Option<u32>;
    /// Write the project's class of device (`identity::COD_VALUE`, `ESP_BT_INIT_COD`).
    fn set_cod(&self) -> Result<(), StackError>;
}

/// An operation run in the stack's own task (Bluedroid BTC): `bt_btc_run` posts it, the platform's
/// trampoline calls [`Bridge::run_quirk`](crate::bridge::Bridge::run_quirk) there. Each carries no
/// data: the argument of the C callbacks was always `NULL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuirkOp {
    /// `policy_changed_cb`: default link policy, then the live link's policy (key 0x04 changed, or
    /// streaming started).
    ApplyPolicy,
    /// `policy_enforce_cb`: sniff although refused: log the power manager, clear the policy again,
    /// force the link active.
    EnforceSniff,
    /// `watch_repair_cb`: the watchdog's repair and its three diagnostic lines.
    WatchRepair,
    /// `watch_disconnect_cb`: HCI Disconnect of the ACL link.
    WatchDisconnect,
    /// `hid_flags_cb`: reset the HID layer's per-connection flags when it is idle.
    ResetHidFlags,
    /// Standby (the PC is gone): HCI Disconnect of the ACL link, the bond stays.
    ReleaseLink,
    /// Debug: set the stale congested flag by hand (command 0x75).
    #[cfg(feature = "debug-cmds")]
    SetCongested,
    /// Debug: fake a stuck power manager (commands 0x73, 0x74).
    #[cfg(feature = "debug-cmds")]
    FakePmPending,
    /// Debug: flip the live link's sniff policy (command 0x71).
    #[cfg(feature = "debug-cmds")]
    StressFlip,
}

/// The power-mode record of the live link (`bt_btc_pm_t`). `known` = the link is in BTM's tables.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PmState {
    pub known: bool,
    pub acl_handle: u16,
    /// The ACL handle with a power command in flight, 0xFFFF = none.
    pub pend_handle: u16,
    /// Sniff interval in 0.625 ms slots.
    pub interval: u16,
    pub state: u8,
}

/// The HID device layer's connection record (`bt_btc_hid_t`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HidState {
    pub ctrl_cid: u16,
    pub intr_cid: u16,
    pub conn_flags: u8,
    pub conn_state: u8,
    pub dev_state: u8,
}

/// L2CAP's view of the controller buffers and of the link (`bt_btc_l2c_t`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct L2cState {
    /// The link is in L2CAP's tables.
    pub known: bool,
    pub window: u16,
    pub buffers: u16,
    pub sent_not_acked: u16,
    pub quota: u16,
    pub partial: u8,
    pub link_state: u8,
}

/// What BTM believes the scan state is (`bt_btc_visibility_t`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanState {
    /// 0 non-discoverable, 1 limited, 2 general.
    pub disc_mode: u16,
    pub inq_window: u16,
    pub inq_interval: u16,
    /// 0 non-connectable, 1 connectable.
    pub conn_mode: u16,
    pub page_window: u16,
    pub page_interval: u16,
    /// The class of device as BTM holds it.
    pub cod: u32,
}

/// Stack-specific repairs and probes (the Bluedroid ones live in the C shim, design 3.3). A stack
/// without them keeps the defaults: every call does nothing and reports failure. Methods marked
/// "BTC" are called only from the stack's own task (inside [`Bridge::on_hid_event`](crate::bridge::Bridge::on_hid_event),
/// [`on_gap_event`](crate::bridge::Bridge::on_gap_event) and [`run_quirk`](crate::bridge::Bridge::run_quirk)).
pub trait StackQuirks {
    /// Run `op` later in the stack's task (`bt_btc_run`). `false` when it could not be queued.
    fn post(&self, _op: QuirkOp) -> bool {
        false
    }
    /// BTC. Default link policy for new ACL links (`BTM_SetDefaultLinkPolicy`).
    fn set_default_policy(&self, _policy: u16) {}
    /// BTC. Allow or forbid sniff, park and hold on the live link to `peer`
    /// (`bta_sys_set_policy` / `bta_sys_clear_policy`); forbidding also wakes a sniffing link.
    fn set_peer_sniff(&self, _allow: bool, _peer: [u8; 6]) {}
    /// BTC. Keep Bluedroid's own power manager out of this link's mode changes while the controller keeps
    /// accepting the sniff requests of the peer: BTA's per-peer policy loses sniff (its power manager then
    /// ignores its own sniff requests, `bta_dm_pm.c:631`), the controller's keeps it. Without this BTA asks
    /// for a 10..18 slot sniff after every report sent (`bta_hd_send_report_act`: busy, idle), and wakes a
    /// 24 slot sniff of the Switch to do it. Does not wake the link. `false` when the stack has no record of the
    /// link (yet): the caller tries again at its next policy call.
    fn pm_quiet(&self, _peer: [u8; 6]) -> bool {
        false
    }
    /// BTM's power-mode record of the link (diagnostics).
    fn pm_state(&self, _peer: [u8; 6]) -> PmState {
        PmState::default()
    }
    /// BTC. Drop a stale "command pending" marker and send HCI Exit_Sniff_Mode. `false` when the link
    /// or the command is not available.
    fn force_active(&self, _peer: [u8; 6]) -> bool {
        false
    }
    /// BTC. Clear the HID layer's stale congested flag; `true` when it was set.
    fn clear_congested(&self) -> bool {
        false
    }
    /// The HID layer's connection record (diagnostics).
    fn hid_state(&self) -> HidState {
        HidState::default()
    }
    /// L2CAP's view of the link (diagnostics).
    fn l2c_state(&self, _peer: [u8; 6]) -> L2cState {
        L2cState::default()
    }
    /// BTC. When the HID layer has no connection, reset its per-connection flags; `true` when it did.
    fn reset_hid_flags_if_idle(&self) -> bool {
        false
    }
    /// BTC. Repair a power manager stuck in "pending"; `true` when BTM's state was stale.
    fn pm_repair(&self, _peer: [u8; 6]) -> bool {
        false
    }
    /// HCI Disconnect of the ACL link; `false` when it could not be sent.
    fn acl_disconnect(&self, _peer: [u8; 6]) -> bool {
        false
    }
    /// Mark the live ACL link to `peer` mutually authenticated (the re-auth race fix, F55). No-op when
    /// the link does not exist.
    fn mark_peer_authenticated(&self, _peer: [u8; 6]) {}
    /// A raw HCI command (`opcode` as in the spec). The controller's answer comes back through
    /// [`Bridge::on_hci_result`](crate::bridge::Bridge::on_hci_result). `false` when it was not sent.
    fn hci_command(&self, _opcode: u16, _params: &[u8]) -> bool {
        false
    }
    /// What BTM believes the scan state and the class of device are.
    fn scan_state(&self) -> ScanState {
        ScanState::default()
    }
    /// Debug. Set the stale congested flag by hand. BTC.
    fn debug_set_congested(&self) {}
    /// Debug. Fake a stuck power manager on the link. BTC.
    fn debug_pm_pending(&self, _peer: [u8; 6]) {}
}

/// The rest of the platform.
pub trait System {
    /// Restart the firmware. The real one never returns; the bridge does nothing after calling it.
    fn restart(&self);
    /// The reset reason of this boot (`esp_reset_reason`).
    fn reset_reason(&self) -> u8;
    /// The status LED, for boards that have one. The bridge does not drive it (the C firmware has no
    /// LED), a platform may.
    fn status_led(&self, _on: bool) {}
    /// Block the calling task (manager context only) for `ms` milliseconds (`vTaskDelay`).
    fn delay_ms(&self, ms: u32);
    /// Wake the manager task (it also wakes itself every 200 ms).
    fn wake_mgr(&self);
    /// Wake the send task: look at everything again.
    fn wake_send(&self);
    /// Debug build: switch the stack's per-report trace on or off.
    fn trace(&self, _on: bool) {}
}

/// Everything the bridge needs. Implemented by every type that implements the six traits.
pub trait Platform: Clock + HostLink + Store + HidDevice + StackQuirks + System {}

impl<T: Clock + HostLink + Store + HidDevice + StackQuirks + System> Platform for T {}

/// Bluetooth address of a stack event, most significant byte first.
pub type BdAddr = [u8; 6];

/// `esp_hidd_conn_state_t`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnState {
    Connected,
    Connecting,
    Disconnected,
    Disconnecting,
    Unknown,
}

/// An event of the HID device layer (`esp_hidd_cb_event_t`), copied out of the stack's union by the
/// platform's callback. Runs in the stack's task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HidEvent<'a> {
    /// `ESP_HIDD_INIT_EVT`. On success the platform registers the app; the bridge logs a failure.
    Init { status: i32 },
    /// `ESP_HIDD_REGISTER_APP_EVT`. The platform has set the class of device and started SDP; the
    /// bridge sets the link policy, then reconnects to the stored host or starts pairing.
    RegisterApp { status: i32 },
    /// `ESP_HIDD_OPEN_EVT`.
    Open {
        status: i32,
        conn: ConnState,
        addr: BdAddr,
    },
    /// `ESP_HIDD_CLOSE_EVT`.
    Close { conn: ConnState },
    /// `ESP_HIDD_SEND_REPORT_EVT`: the outcome of one send call. `status` 0 = success.
    SendReport {
        status: i32,
        reason: u8,
        report_type: u8,
        report_id: u8,
    },
    /// `ESP_HIDD_INTR_DATA_EVT`: an output report on the interrupt channel (body without the id).
    IntrData { report_id: u8, data: &'a [u8] },
    /// `ESP_HIDD_SET_REPORT_EVT`.
    SetReport {
        report_type: u8,
        report_id: u8,
        data: &'a [u8],
    },
    /// `ESP_HIDD_GET_REPORT_EVT`.
    GetReport { report_type: u8, report_id: u8 },
    /// `ESP_HIDD_VC_UNPLUG_EVT`.
    VcUnplug { status: i32 },
}

/// An event of the GAP layer the bridge cares about. The pairing confirmations (SSP confirm, PIN)
/// are answered by the platform, they carry no decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapEvent {
    /// `ESP_BT_GAP_AUTH_CMPL_EVT`. `status` 0 = success.
    AuthComplete { status: i32, addr: BdAddr },
    /// `ESP_BT_GAP_MODE_CHG_EVT`: the link's power mode. `interval` in 0.625 ms slots (sniff only).
    ModeChange { sniff: bool, interval: u16 },
    /// `ESP_BT_GAP_ACL_CONN_CMPL_STAT_EVT`.
    AclConnected { ok: bool, addr: BdAddr },
    /// `ESP_BT_GAP_ACL_DISCONN_CMPL_STAT_EVT`. `reason` is the stack's whole value, `0x100 | HCI reason`
    /// (`0x113` = the Switch terminated the link), printed `0x{:02X}` as the C firmware does.
    AclDisconnected { reason: u32 },
}
