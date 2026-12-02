//! The state the firmware's tasks share: the `volatile` flags of `bt_hid.c` as atomics, and the
//! structures its three spinlocks guarded as critical-section cells (docs/V2-DESIGN.md 3.6).

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

use critical_section::Mutex;

use crate::pace::{Align, Backoff};
use crate::report::Pro;
use crate::stats::{BridgeStats, TxQueue};
use crate::time::Us32;
use crate::watch::LinkWatch;

/// A `volatile bool`: release on write, acquire on read, so "closing before disconnect" (C) holds.
pub(crate) struct Flag(AtomicBool);

impl Flag {
    pub const fn new(v: bool) -> Self {
        Self(AtomicBool::new(v))
    }
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    pub fn set(&self, v: bool) {
        self.0.store(v, Ordering::Release);
    }
    /// Set it and return what it was.
    pub fn swap(&self, v: bool) -> bool {
        self.0.swap(v, Ordering::AcqRel)
    }
}

/// A `volatile uint32_t`.
pub(crate) struct Cnt(AtomicU32);

impl Cnt {
    pub const fn new(v: u32) -> Self {
        Self(AtomicU32::new(v))
    }
    pub fn get(&self) -> u32 {
        self.0.load(Ordering::Acquire)
    }
    pub fn set(&self, v: u32) {
        self.0.store(v, Ordering::Release);
    }
    /// `++x`: the new value (wrapping).
    pub fn inc(&self) -> u32 {
        self.0.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
    }
}

/// A `volatile uint8_t`.
pub(crate) struct Byte(AtomicU8);

impl Byte {
    pub const fn new(v: u8) -> Self {
        Self(AtomicU8::new(v))
    }
    pub fn get(&self) -> u8 {
        self.0.load(Ordering::Acquire)
    }
    pub fn set(&self, v: u8) {
        self.0.store(v, Ordering::Release);
    }
    pub fn swap(&self, v: u8) -> u8 {
        self.0.swap(v, Ordering::AcqRel)
    }
    /// `++x`: the new value (wrapping).
    pub fn inc(&self) -> u8 {
        self.0.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
    }
}

/// A structure behind a critical section (C: a `portMUX` spinlock). Hold it for a copy or a short
/// computation, never across a call into the platform.
///
/// Never from an ISR: on the ESP32 the `critical-section` implementation of esp-idf-hal is one global
/// FreeRTOS recursive mutex (it blocks, and it is not a spinlock), so it is for tasks only. The bridge has
/// no ISR entry; keep it that way.
pub(crate) struct Shared<T>(Mutex<RefCell<T>>);

impl<T> Shared<T> {
    pub const fn new(v: T) -> Self {
        Self(Mutex::new(RefCell::new(v)))
    }
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        critical_section::with(|cs| f(&mut self.0.borrow_ref_mut(cs)))
    }
}

/// The newest INPUT frame (`s_input*`, guarded by `s_in_lock`).
pub(crate) struct InputSlot {
    /// The 45-byte payload as received.
    pub payload: [u8; 45],
    /// Platform time the last byte of the frame was parsed (64 bit, as C).
    pub arrival_us: i64,
    pub valid: bool,
    /// The frame is not carried by a report yet.
    pub unsent: bool,
    /// EWMA of the INPUT interval, 0 = not known.
    pub period_us: u32,
}

impl InputSlot {
    pub const fn new() -> Self {
        Self {
            payload: [0; 45],
            arrival_us: 0,
            valid: false,
            unsent: false,
            period_us: 0,
        }
    }
}

/// The STATS counters and the send-call queue (`s_stats`, `s_txq`, guarded by `s_stats_lock`).
pub(crate) struct Counters {
    pub stats: BridgeStats,
    pub txq: TxQueue,
}

/// The congestion back-off and the two send stamps (guarded by `s_pace_lock`).
pub(crate) struct PaceState {
    pub backoff: Backoff,
    /// Time of the last 0x30 report handed to the stack, 0 = none since the connect.
    pub last_sent: Us32,
    /// The one before it, which stands again when the stack refuses the newest.
    pub prev_sent: Us32,
}

/// The addresses of the host and of the live link (`s_host`, `s_link_addr`) and whether BTA's
/// per-peer policy has sniff cleared on it (`s_peer_sniff_cleared`).
pub(crate) struct Peer {
    pub host: [u8; 6],
    pub link_addr: [u8; 6],
    pub sniff_cleared: bool,
    /// BTA's own power manager is kept out of this link's mode changes (`StackQuirks::pm_quiet`): sniff is
    /// allowed in the controller, so the Switch decides alone.
    pub pm_quiet: bool,
}

/// Which cadence the send task follows (`PHASE_*`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    None,
    Handshake,
    Fixed,
    OnArrival,
}

/// The send task's locals.
#[derive(Clone, Copy)]
pub(crate) struct SendLocal {
    /// Previous tick of the fixed cadence.
    pub tick: Us32,
    pub phase: Phase,
    pub was_fresh: bool,
    pub align: Align,
}

/// Results of the raw HCI probes the queue holds: the manager sends four 40 ms apart and drains the queue
/// between them, so eight is more than ever waits.
const HCI_QUEUE: usize = 8;

/// One answer of the controller to a raw HCI command, as the stack's task got it. Only the first 12
/// parameter bytes are ever printed.
#[derive(Clone, Copy)]
pub(crate) struct HciResult {
    pub opcode: u16,
    pub status: u8,
    pub len: u8,
    pub params: [u8; 12],
}

impl HciResult {
    pub fn new(opcode: u16, status: u8, params: &[u8]) -> Self {
        let mut p = [0u8; 12];
        let len = params.len().min(p.len());
        if let (Some(dst), Some(src)) = (p.get_mut(..len), params.get(..len)) {
            dst.copy_from_slice(src);
        }
        Self {
            opcode,
            status,
            len: len as u8,
            params: p,
        }
    }

    /// The parameter bytes that are meant.
    pub fn params(&self) -> &[u8] {
        self.params.get(..usize::from(self.len)).unwrap_or(&[])
    }
}

/// A small FIFO from the stack's task (which must not format a LOG line on its small stack) to the manager.
pub(crate) struct HciQueue {
    items: [HciResult; HCI_QUEUE],
    head: usize,
    len: usize,
}

impl HciQueue {
    pub const fn new() -> Self {
        Self {
            items: [HciResult {
                opcode: 0,
                status: 0,
                len: 0,
                params: [0; 12],
            }; HCI_QUEUE],
            head: 0,
            len: 0,
        }
    }

    /// Queue a result. Full: the answer is dropped (a diagnostic line, never needed for the logic).
    pub fn push(&mut self, r: HciResult) -> bool {
        if self.len == HCI_QUEUE {
            return false;
        }
        let at = (self.head + self.len) % HCI_QUEUE;
        if let Some(slot) = self.items.get_mut(at) {
            *slot = r;
            self.len += 1;
            return true;
        }
        false
    }

    pub fn pop(&mut self) -> Option<HciResult> {
        if self.len == 0 {
            return None;
        }
        let r = self.items.get(self.head).copied();
        self.head = (self.head + 1) % HCI_QUEUE;
        self.len -= 1;
        r
    }
}

/// The manager task's locals.
pub(crate) struct MgrLocal {
    pub watch: LinkWatch,
    pub watch_epoch: u32,
    pub forget_deadline: u32,
    pub wake_giveup: u32,
    /// 0 = none.
    pub cod_rescan_at: u32,
    pub cod_announced: bool,
    #[cfg(feature = "debug-cmds")]
    pub stress_next: u32,
    #[cfg(feature = "debug-cmds")]
    pub stress_flip: bool,
}

/// The flags and counters of `bt_hid.c`, written and read by several tasks.
pub(crate) struct Flags {
    pub state: Byte,
    pub connected: Flag,
    pub streaming: Flag,
    /// Set once a sleep, disconnect, forget or close is under way, until the next connection: no
    /// 0x30 goes out any more.
    pub closing: Flag,
    pub have_host: Flag,
    /// Mirror of `s_pro.player_lights` for STATUS (written wherever `Pro` changes it).
    pub lights: Byte,
    /// No reports before this time (ms).
    pub hold_until_ms: Cnt,
    /// The effective min gap: the configured one doubled by back-off.
    pub gap_ms: Cnt,
    pub sub_logged: Cnt,

    pub sniff_interval: Cnt,
    pub sniff_entries: Cnt,
    pub sniff_entries_logged: Cnt,
    pub sniff_forced: Flag,
    pub pause_done: Flag,
    pub pause_active: Flag,
    pub pause_start_ms: Cnt,
    pub sniff_enforce_ms: Cnt,
    pub sniff_enforce_tries: Cnt,

    /// Power saving auto (key 0x04 = 2), see `sniff.rs`: the Switch put this link into a long sniff, which is
    /// accepted for the rest of the link. Reset per connection.
    pub sniff_accepted: Flag,
    /// Auto: which decision the last LOG line told (`SNIFF_VIEW_*`), so a change is logged once. Per connection.
    pub sniff_view: Byte,
    /// Auto: links that the Switch ended after a refused sniff taught the firmware to accept sniff on every
    /// link. Not per connection: ends with standby, the Switch holding the link active, a CONFIG of key 0x04
    /// or 0xFF, or a reset.
    pub sniff_learned: Flag,
    /// Time (ms, never 0) sniff was last refused or cleared on this link, 0 = not on this one.
    pub sniff_refused_ms: Cnt,
    /// Links ended by the Switch after a refused sniff, counted from `sniff_strike_ms` (ms, never 0).
    pub sniff_strikes: Byte,
    pub sniff_strike_ms: Cnt,
    /// Since when the learned link has been active while streaming (ms, never 0), 0 = not active or not
    /// learned.
    pub sniff_active_ms: Cnt,
    /// Pacing (see `Bridge::sniff_pace_ms`): the sniff interval of the link, in slots, that the pace keeps
    /// after the link left sniff, until `sniff_pace_until_ms` (ms, never 0; 0 = no hold running).
    pub sniff_pace_slots: Cnt,
    pub sniff_pace_until_ms: Cnt,

    pub accepted_total: Cnt,
    /// `status << 16 | reason << 8 | report type` of the last refused send.
    pub last_refusal: Cnt,
    pub conn_epoch: Cnt,
    pub watch_strikes: Byte,

    pub connect_inflight: Flag,
    pub connect_start_ms: Cnt,
    pub next_connect_ms: Cnt,
    pub connect_fails: Cnt,
    pub busy_fails: Cnt,
    pub auth_fails: Byte,

    pub save_host_req: Flag,
    pub forget_req: Flag,
    pub disconnect_req: Flag,
    pub host_gone_req: Flag,
    pub vc_unplug_done: Flag,
    pub vc_unplug_failed: Flag,
    pub sleep_requested: Flag,
    pub asleep: Flag,
    pub wake_req: Flag,
    pub forgetting: Flag,
    pub wake_giveup_active: Flag,

    /// Standby: the PC is not present (no INPUT for `host_idle_ms`), so the Switch is neither paged nor
    /// allowed to connect: not connectable, not discoverable, STATUS 0. Cleared by pairing mode and when the
    /// PC is present again. The manager task decides it (enters and leaves); the stack's task only reads it.
    pub standby: Flag,
    /// The RX task already woke the manager for the first INPUT of a standby.
    pub standby_woken: Flag,
    /// The live link came up from pairing mode: the PC rule waits until it has streamed once.
    pub pair_link: Flag,
    /// Attempts made to release the live link for standby, when the next one is due and when the first one
    /// was made (ms).
    pub release_tries: Cnt,
    pub release_at_ms: Cnt,
    pub release_since_ms: Cnt,
    /// The stack had no ACL record to disconnect (the stack's task found none): the link is not what the
    /// HID layer believes it is.
    pub release_no_acl: Flag,
    /// The HID app is registered: from now on the manager repairs a state that no task owns.
    pub registered: Flag,
    /// Boot with a stored host and no INPUT: the manager enters standby (the stack's task only asks).
    pub boot_req: Flag,

    /// 0 = nothing to log.
    pub log_cod_at_ms: Cnt,

    #[cfg(feature = "debug-cmds")]
    pub debug_no_flag_fix: Flag,
    #[cfg(feature = "debug-cmds")]
    pub nopage_until_ms: Cnt,
    #[cfg(feature = "debug-cmds")]
    pub fake_until_ms: Cnt,
    #[cfg(feature = "debug-cmds")]
    pub stress_until_ms: Cnt,
}

impl Flags {
    pub const fn new() -> Self {
        Self {
            state: Byte::new(0),
            connected: Flag::new(false),
            streaming: Flag::new(false),
            closing: Flag::new(false),
            have_host: Flag::new(false),
            lights: Byte::new(0),
            hold_until_ms: Cnt::new(0),
            gap_ms: Cnt::new(0),
            sub_logged: Cnt::new(0),
            sniff_interval: Cnt::new(0),
            sniff_entries: Cnt::new(0),
            sniff_entries_logged: Cnt::new(0),
            sniff_forced: Flag::new(false),
            pause_done: Flag::new(false),
            pause_active: Flag::new(false),
            pause_start_ms: Cnt::new(0),
            sniff_enforce_ms: Cnt::new(0),
            sniff_enforce_tries: Cnt::new(0),
            sniff_accepted: Flag::new(false),
            sniff_view: Byte::new(0),
            sniff_learned: Flag::new(false),
            sniff_refused_ms: Cnt::new(0),
            sniff_strikes: Byte::new(0),
            sniff_strike_ms: Cnt::new(0),
            sniff_active_ms: Cnt::new(0),
            sniff_pace_slots: Cnt::new(0),
            sniff_pace_until_ms: Cnt::new(0),
            accepted_total: Cnt::new(0),
            last_refusal: Cnt::new(0),
            conn_epoch: Cnt::new(0),
            watch_strikes: Byte::new(0),
            connect_inflight: Flag::new(false),
            connect_start_ms: Cnt::new(0),
            next_connect_ms: Cnt::new(0),
            connect_fails: Cnt::new(0),
            busy_fails: Cnt::new(0),
            auth_fails: Byte::new(0),
            save_host_req: Flag::new(false),
            forget_req: Flag::new(false),
            disconnect_req: Flag::new(false),
            host_gone_req: Flag::new(false),
            vc_unplug_done: Flag::new(false),
            vc_unplug_failed: Flag::new(false),
            sleep_requested: Flag::new(false),
            asleep: Flag::new(false),
            wake_req: Flag::new(false),
            forgetting: Flag::new(false),
            wake_giveup_active: Flag::new(false),
            standby: Flag::new(false),
            standby_woken: Flag::new(false),
            pair_link: Flag::new(false),
            release_tries: Cnt::new(0),
            release_at_ms: Cnt::new(0),
            release_since_ms: Cnt::new(0),
            release_no_acl: Flag::new(false),
            registered: Flag::new(false),
            boot_req: Flag::new(false),
            log_cod_at_ms: Cnt::new(0),
            #[cfg(feature = "debug-cmds")]
            debug_no_flag_fix: Flag::new(false),
            #[cfg(feature = "debug-cmds")]
            nopage_until_ms: Cnt::new(0),
            #[cfg(feature = "debug-cmds")]
            fake_until_ms: Cnt::new(0),
            #[cfg(feature = "debug-cmds")]
            stress_until_ms: Cnt::new(0),
        }
    }
}

/// `Pro` is created once Bluetooth is up (its SPI image is seeded from the controller's address).
pub(crate) type ProCell = Shared<Option<Pro>>;
