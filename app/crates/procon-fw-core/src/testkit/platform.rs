//! The fakes behind the simulation: a clock the test sets, a host that records frames, a stack that
//! records calls and refuses, drops or stalls on request, a store and a system. [`FakePlatform`]
//! implements every [`hal`](crate::hal) trait on top of them, so a `Bridge<FakePlatform>` runs on the
//! host. Nothing here is time-dependent by itself: the [`Sim`](super::Sim) driver moves the clock and
//! delivers the events the fakes ask for.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::string::String;
use std::vec::Vec;

use procon_protocol::{T_LOG, T_RUMBLE, T_STATS, T_STATUS};

use crate::hal::{
    BdAddr, Clock, ConnState, GapEvent, HandshakeRsp, HidDevice, HidEvent, HidState, HostLink,
    L2cState, PmState, QuirkOp, ScanState, StackError, StackQuirks, Store, System, Visibility,
};
use crate::identity::COD_VALUE;

/// Which task a call came from (the simulation sets it around every delivery).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ctx {
    Boot,
    /// The link RX task.
    Rx,
    /// The send task.
    Send,
    /// The stack's own task (BTC).
    Btc,
    /// The manager task.
    Mgr,
    /// The status task.
    Status,
}

/// One record of a log: the order it happened in, when, from which task.
#[derive(Debug, Clone, PartialEq)]
pub struct Rec<T> {
    pub seq: u64,
    pub t_us: i64,
    pub ctx: Ctx,
    pub what: T,
}

/// A frame the firmware sent to the PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub ftype: u8,
    pub payload: Vec<u8>,
}

impl Frame {
    /// The LOG text, `None` for another frame type.
    pub fn text(&self) -> Option<String> {
        (self.ftype == T_LOG).then(|| String::from_utf8_lossy(&self.payload).into_owned())
    }
}

/// A call into the stack, the store or the system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    SendReport { id: u8, body: [u8; 48], ok: bool },
    Handshake(HandshakeRsp),
    Connect(BdAddr),
    Disconnect,
    VcUnplug,
    SetVisibility(Visibility),
    RemoveBonds,
    SetCod,
    Post { op: QuirkOp, queued: bool },
    SetDefaultPolicy(u16),
    SetPeerSniff { allow: bool, peer: BdAddr },
    PmQuiet(BdAddr),
    ForceActive,
    ClearCongested,
    ResetHidFlagsIfIdle,
    PmRepair,
    AclDisconnect,
    MarkAuthenticated(BdAddr),
    Hci { opcode: u16, params: Vec<u8> },
    StoreSetU16 { key: String, value: u16 },
    StoreSetAddr { key: String, value: BdAddr },
    StoreErase(String),
    StoreCommit,
    Restart,
    Delay(u32),
    WakeMgr,
    WakeSend,
    Trace(bool),
}

/// What the platform is about to do, handed to the probe of [`FakePlatform::set_probe`] before it is
/// recorded or takes effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe<'a> {
    /// A call into the stack, the store or the system.
    Call(&'a Call),
    /// A frame to the PC (`procon_protocol::T_*`).
    Frame(u8),
}

/// The probe of [`FakePlatform::set_probe`].
type ProbeFn = Rc<dyn Fn(&Probe<'_>)>;

/// The clock: the test sets it, nothing moves it.
#[derive(Default)]
pub struct FakeClock {
    us: Cell<i64>,
}

impl FakeClock {
    pub fn set(&self, us: i64) {
        self.us.set(us);
    }
    pub fn advance(&self, us: i64) {
        self.us.set(self.us.get() + us);
    }
    pub fn get(&self) -> i64 {
        self.us.get()
    }
}

/// The host side of the serial link: records every frame.
#[derive(Default)]
pub struct FakeHost {
    frames: RefCell<Vec<Rec<Frame>>>,
    /// The link refuses frames while set.
    pub refuse: Cell<bool>,
}

impl FakeHost {
    pub fn frames(&self) -> Vec<Rec<Frame>> {
        self.frames.borrow().clone()
    }
    pub fn clear(&self) {
        self.frames.borrow_mut().clear();
    }
    /// The LOG lines, with the time (µs) each was sent.
    pub fn logs(&self) -> Vec<(i64, String)> {
        self.frames
            .borrow()
            .iter()
            .filter_map(|r| r.what.text().map(|s| (r.t_us, s)))
            .collect()
    }
    /// Only the texts.
    pub fn log_texts(&self) -> Vec<String> {
        self.logs().into_iter().map(|(_, s)| s).collect()
    }
    /// Frames of one type.
    pub fn of_type(&self, ftype: u8) -> Vec<Rec<Frame>> {
        self.frames
            .borrow()
            .iter()
            .filter(|r| r.what.ftype == ftype)
            .cloned()
            .collect()
    }
    /// The STATUS frames as `(state, lights)`.
    pub fn statuses(&self) -> Vec<(u8, u8)> {
        self.of_type(T_STATUS)
            .iter()
            .map(|r| (r.what.payload[0], r.what.payload[1]))
            .collect()
    }
    /// The RUMBLE payloads.
    pub fn rumbles(&self) -> Vec<Vec<u8>> {
        self.of_type(T_RUMBLE)
            .into_iter()
            .map(|r| r.what.payload)
            .collect()
    }
    /// The STATS frames, parsed.
    pub fn stats(&self) -> Vec<(i64, procon_protocol::Stats)> {
        self.of_type(T_STATS)
            .into_iter()
            .filter_map(|r| {
                procon_protocol::parse_stats(&r.what.payload)
                    .ok()
                    .map(|s| (r.t_us, s))
            })
            .collect()
    }
}

/// What a connect attempt does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectPlan {
    /// OPEN with success after `after_us`.
    Open { after_us: i64 },
    /// OPEN with this status (not success) after `after_us`.
    Fail { status: i32, after_us: i64 },
    /// No event at all: the attempt hangs.
    Silent,
}

/// Something the stack will do later: the simulation turns it into a delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    Hid { after_us: i64, ev: OwnedHid },
    Gap { after_us: i64, ev: GapEvent },
    Quirk(QuirkOp),
    Hci { opcode: u16, params: Vec<u8> },
    WakeSend,
    WakeMgr,
}

/// A [`HidEvent`] that owns its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnedHid {
    Init {
        status: i32,
    },
    RegisterApp {
        status: i32,
    },
    Open {
        status: i32,
        conn: ConnState,
        addr: BdAddr,
    },
    Close {
        conn: ConnState,
    },
    SendReport {
        status: i32,
        reason: u8,
        report_type: u8,
        report_id: u8,
    },
    IntrData {
        report_id: u8,
        data: Vec<u8>,
    },
    SetReport {
        report_type: u8,
        report_id: u8,
        data: Vec<u8>,
    },
    GetReport {
        report_type: u8,
        report_id: u8,
    },
    VcUnplug {
        status: i32,
    },
}

impl OwnedHid {
    pub fn as_event(&self) -> HidEvent<'_> {
        match self {
            Self::Init { status } => HidEvent::Init { status: *status },
            Self::RegisterApp { status } => HidEvent::RegisterApp { status: *status },
            Self::Open { status, conn, addr } => HidEvent::Open {
                status: *status,
                conn: *conn,
                addr: *addr,
            },
            Self::Close { conn } => HidEvent::Close { conn: *conn },
            Self::SendReport {
                status,
                reason,
                report_type,
                report_id,
            } => HidEvent::SendReport {
                status: *status,
                reason: *reason,
                report_type: *report_type,
                report_id: *report_id,
            },
            Self::IntrData { report_id, data } => HidEvent::IntrData {
                report_id: *report_id,
                data,
            },
            Self::SetReport {
                report_type,
                report_id,
                data,
            } => HidEvent::SetReport {
                report_type: *report_type,
                report_id: *report_id,
                data,
            },
            Self::GetReport {
                report_type,
                report_id,
            } => HidEvent::GetReport {
                report_type: *report_type,
                report_id: *report_id,
            },
            Self::VcUnplug { status } => HidEvent::VcUnplug { status: *status },
        }
    }
}

/// The Bluetooth stack: records every call and behaves as told. Knobs are public.
pub struct FakeStack {
    /// `send_report` fails at the call (the stack is not ready, busy, no memory).
    pub send_fails: Cell<bool>,
    /// While the clock is before this (µs), the stack accepts a report at the call but the event
    /// says it was refused (`status`, `reason`).
    pub refuse_until_us: Cell<i64>,
    pub refuse_status: Cell<i32>,
    pub refuse_reason: Cell<u8>,
    /// Delay of the send-complete event after the call.
    pub send_event_after_us: Cell<i64>,
    /// The report type the send-complete events carry. A send refused early in the BTC task (BUSY, not
    /// initialised) reports 0 instead of INPUT.
    pub event_report_type: Cell<u8>,
    /// What the next connect attempts do; when empty, [`FakeStack::default_connect`].
    pub connect_plan: RefCell<VecDeque<ConnectPlan>>,
    pub default_connect: Cell<ConnectPlan>,
    /// `connect` fails at the call with this error.
    pub connect_err: Cell<Option<i32>>,
    pub disconnect_err: Cell<Option<i32>>,
    /// The HID disconnect is accepted but the link does not drop and no close event follows.
    pub disconnect_silent: Cell<bool>,
    pub unplug_err: Cell<Option<i32>>,
    /// The unplug is accepted but no event follows.
    pub unplug_silent: Cell<bool>,
    pub visibility_err: Cell<Option<i32>>,
    pub scan: Cell<ScanState>,
    pub set_cod_err: Cell<Option<i32>>,
    pub cod: Cell<Option<u32>>,
    pub local: Cell<BdAddr>,
    pub pm: Cell<PmState>,
    pub hid: Cell<HidState>,
    pub l2c: Cell<L2cState>,
    /// The HID layer's congested flag (the next `clear_congested` returns it and clears it).
    pub congested: Cell<bool>,
    pub pm_stale: Cell<bool>,
    pub force_active_ok: Cell<bool>,
    pub acl_disconnect_ok: Cell<bool>,
    /// The ACL disconnect is accepted but the link does not drop (the Switch no longer acks).
    pub acl_silent: Cell<bool>,
    pub hci_ok: Cell<bool>,
    pub post_ok: Cell<bool>,
    pending: RefCell<Vec<Pending>>,
}

impl FakeStack {
    fn new() -> Self {
        Self {
            send_fails: Cell::new(false),
            refuse_until_us: Cell::new(0),
            refuse_status: Cell::new(1),
            refuse_reason: Cell::new(8),
            send_event_after_us: Cell::new(100),
            event_report_type: Cell::new(crate::hal::report_type::INPUT),
            connect_plan: RefCell::new(VecDeque::new()),
            default_connect: Cell::new(ConnectPlan::Open { after_us: 40_000 }),
            connect_err: Cell::new(None),
            disconnect_err: Cell::new(None),
            disconnect_silent: Cell::new(false),
            unplug_err: Cell::new(None),
            unplug_silent: Cell::new(false),
            visibility_err: Cell::new(None),
            scan: Cell::new(ScanState {
                disc_mode: 0,
                inq_window: 18,
                inq_interval: 2048,
                conn_mode: 0,
                page_window: 18,
                page_interval: 2048,
                cod: COD_VALUE,
            }),
            set_cod_err: Cell::new(None),
            cod: Cell::new(Some(COD_VALUE)),
            local: Cell::new([0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21]),
            pm: Cell::new(PmState {
                known: true,
                acl_handle: 0x0080,
                pend_handle: 0xFFFF,
                interval: 0,
                state: 0,
            }),
            hid: Cell::new(HidState {
                ctrl_cid: 0x0041,
                intr_cid: 0x0040,
                conn_flags: 0,
                conn_state: 4,
                dev_state: 3,
            }),
            l2c: Cell::new(L2cState {
                known: true,
                window: 8,
                buffers: 8,
                sent_not_acked: 0,
                quota: 8,
                partial: 0,
                link_state: 2,
            }),
            congested: Cell::new(false),
            pm_stale: Cell::new(false),
            force_active_ok: Cell::new(true),
            acl_disconnect_ok: Cell::new(true),
            acl_silent: Cell::new(false),
            hci_ok: Cell::new(true),
            post_ok: Cell::new(true),
            pending: RefCell::new(Vec::new()),
        }
    }

    /// Take what the stack wants delivered later.
    pub fn take_pending(&self) -> Vec<Pending> {
        std::mem::take(&mut *self.pending.borrow_mut())
    }

    fn push(&self, p: Pending) {
        self.pending.borrow_mut().push(p);
    }
}

/// An in-memory NVS namespace.
#[derive(Default)]
pub struct FakeStore {
    u16s: RefCell<BTreeMap<String, u16>>,
    addrs: RefCell<BTreeMap<String, BdAddr>>,
}

impl FakeStore {
    pub fn u16_of(&self, key: &str) -> Option<u16> {
        self.u16s.borrow().get(key).copied()
    }
    pub fn addr_of(&self, key: &str) -> Option<BdAddr> {
        self.addrs.borrow().get(key).copied()
    }
    pub fn put_u16(&self, key: &str, v: u16) {
        self.u16s.borrow_mut().insert(key.into(), v);
    }
    pub fn put_addr(&self, key: &str, v: BdAddr) {
        self.addrs.borrow_mut().insert(key.into(), v);
    }
}

/// A complete fake platform: every hal trait.
pub struct FakePlatform {
    pub clock: FakeClock,
    pub host: FakeHost,
    pub stack: FakeStack,
    pub store: FakeStore,
    pub reset_reason: Cell<u8>,
    ctx: Cell<Ctx>,
    seq: Cell<u64>,
    calls: RefCell<Vec<Rec<Call>>>,
    wake_send: Cell<bool>,
    wake_mgr: Cell<bool>,
    probe: RefCell<Option<ProbeFn>>,
}

impl Default for FakePlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl FakePlatform {
    pub fn new() -> Self {
        Self {
            clock: FakeClock::default(),
            host: FakeHost::default(),
            stack: FakeStack::new(),
            store: FakeStore::default(),
            reset_reason: Cell::new(1),
            ctx: Cell::new(Ctx::Boot),
            seq: Cell::new(0),
            calls: RefCell::new(Vec::new()),
            wake_send: Cell::new(false),
            wake_mgr: Cell::new(false),
            probe: RefCell::new(None),
        }
    }

    /// Run `f` before every call and every frame of the platform, in the task that makes it, before it
    /// is recorded or takes effect. A test uses it to let another task run at that very point (a
    /// manager pass in the middle of a stack event), as two cores would. `f` may call back into the
    /// bridge and into the platform; it must guard itself against its own re-entry.
    pub fn set_probe(&self, f: impl Fn(&Probe<'_>) + 'static) {
        *self.probe.borrow_mut() = Some(Rc::new(f));
    }

    /// Remove the probe.
    pub fn clear_probe(&self) {
        *self.probe.borrow_mut() = None;
    }

    fn fire(&self, p: &Probe<'_>) {
        let f = self.probe.borrow().clone();
        if let Some(f) = f {
            f(p);
        }
    }

    pub fn set_ctx(&self, ctx: Ctx) {
        self.ctx.set(ctx);
    }

    pub fn ctx(&self) -> Ctx {
        self.ctx.get()
    }

    fn rec<T>(&self, what: T) -> Rec<T> {
        let seq = self.seq.get();
        self.seq.set(seq + 1);
        Rec {
            seq,
            t_us: self.clock.get(),
            ctx: self.ctx.get(),
            what,
        }
    }

    fn call(&self, c: Call) {
        self.fire(&Probe::Call(&c));
        let r = self.rec(c);
        self.calls.borrow_mut().push(r);
    }

    /// Every call so far, in order.
    pub fn calls(&self) -> Vec<Rec<Call>> {
        self.calls.borrow().clone()
    }

    /// The calls that match `f`.
    pub fn calls_where(&self, f: impl Fn(&Call) -> bool) -> Vec<Rec<Call>> {
        self.calls
            .borrow()
            .iter()
            .filter(|r| f(&r.what))
            .cloned()
            .collect()
    }

    /// `(time, id, body)` of every report handed to the stack with `id`, whether or not it was accepted.
    pub fn reports(&self, id: u8) -> Vec<(i64, [u8; 48], bool)> {
        self.calls
            .borrow()
            .iter()
            .filter_map(|r| match &r.what {
                Call::SendReport { id: i, body, ok } if *i == id => Some((r.t_us, *body, *ok)),
                _ => None,
            })
            .collect()
    }

    /// The number of calls so far; use it to look only at what happens next.
    pub fn mark(&self) -> usize {
        self.calls.borrow().len()
    }

    /// The calls since `mark`.
    pub fn since(&self, mark: usize) -> Vec<Rec<Call>> {
        self.calls.borrow()[mark..].to_vec()
    }

    pub fn restarts(&self) -> usize {
        self.calls_where(|c| *c == Call::Restart).len()
    }

    /// Take the wake-ups asked for since the last call: `(send, mgr)`.
    pub fn take_wakes(&self) -> (bool, bool) {
        (self.wake_send.replace(false), self.wake_mgr.replace(false))
    }
}

impl Clock for FakePlatform {
    fn micros(&self) -> i64 {
        self.clock.get()
    }
}

impl HostLink for FakePlatform {
    fn send(&self, ftype: u8, payload: &[u8]) -> bool {
        self.fire(&Probe::Frame(ftype));
        if self.host.refuse.get() {
            return false;
        }
        let r = self.rec(Frame {
            ftype,
            payload: payload.to_vec(),
        });
        self.host.frames.borrow_mut().push(r);
        true
    }

    fn send_pong(&self, _token: [u8; 4]) {}
}

impl Store for FakePlatform {
    fn get_u16(&self, key: &str) -> Option<u16> {
        self.store.u16_of(key)
    }
    fn set_u16(&self, key: &str, value: u16) -> bool {
        self.call(Call::StoreSetU16 {
            key: key.into(),
            value,
        });
        self.store.put_u16(key, value);
        true
    }
    fn get_addr(&self, key: &str) -> Option<[u8; 6]> {
        self.store.addr_of(key)
    }
    fn set_addr(&self, key: &str, value: [u8; 6]) -> bool {
        self.call(Call::StoreSetAddr {
            key: key.into(),
            value,
        });
        self.store.put_addr(key, value);
        true
    }
    fn erase(&self, key: &str) -> bool {
        self.call(Call::StoreErase(key.into()));
        self.store.u16s.borrow_mut().remove(key);
        self.store.addrs.borrow_mut().remove(key);
        true
    }
    fn commit(&self) -> bool {
        self.call(Call::StoreCommit);
        true
    }
}

impl HidDevice for FakePlatform {
    fn send_report(&self, id: u8, body: &[u8; 48]) -> Result<(), StackError> {
        let s = &self.stack;
        if s.send_fails.get() {
            self.call(Call::SendReport {
                id,
                body: *body,
                ok: false,
            });
            return Err(StackError::new(0x103));
        }
        self.call(Call::SendReport {
            id,
            body: *body,
            ok: true,
        });
        let refused = self.clock.get() < s.refuse_until_us.get();
        s.push(Pending::Hid {
            after_us: s.send_event_after_us.get(),
            ev: OwnedHid::SendReport {
                status: if refused { s.refuse_status.get() } else { 0 },
                reason: if refused { s.refuse_reason.get() } else { 0 },
                report_type: s.event_report_type.get(),
                report_id: id,
            },
        });
        Ok(())
    }

    fn handshake(&self, rsp: HandshakeRsp) {
        self.call(Call::Handshake(rsp));
    }

    fn connect(&self, host: [u8; 6]) -> Result<(), StackError> {
        self.call(Call::Connect(host));
        let s = &self.stack;
        if let Some(code) = s.connect_err.get() {
            return Err(StackError::new(code));
        }
        let plan = s
            .connect_plan
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| s.default_connect.get());
        match plan {
            ConnectPlan::Open { after_us } => s.push(Pending::Hid {
                after_us,
                ev: OwnedHid::Open {
                    status: 0,
                    conn: ConnState::Connected,
                    addr: host,
                },
            }),
            ConnectPlan::Fail { status, after_us } => s.push(Pending::Hid {
                after_us,
                ev: OwnedHid::Open {
                    status,
                    conn: ConnState::Disconnected,
                    addr: host,
                },
            }),
            ConnectPlan::Silent => {}
        }
        Ok(())
    }

    fn disconnect(&self) -> Result<(), StackError> {
        self.call(Call::Disconnect);
        let s = &self.stack;
        if let Some(code) = s.disconnect_err.get() {
            return Err(StackError::new(code));
        }
        if s.disconnect_silent.get() {
            return Ok(());
        }
        s.push(Pending::Hid {
            after_us: 5_000,
            ev: OwnedHid::Close {
                conn: ConnState::Disconnected,
            },
        });
        s.push(Pending::Gap {
            after_us: 5_500,
            ev: GapEvent::AclDisconnected { reason: 0x116 },
        });
        Ok(())
    }

    fn virtual_cable_unplug(&self) -> Result<(), StackError> {
        self.call(Call::VcUnplug);
        let s = &self.stack;
        if let Some(code) = s.unplug_err.get() {
            return Err(StackError::new(code));
        }
        if !s.unplug_silent.get() {
            s.push(Pending::Hid {
                after_us: 10_000,
                ev: OwnedHid::VcUnplug { status: 0 },
            });
        }
        Ok(())
    }

    fn set_visibility(&self, v: Visibility) -> Result<(), StackError> {
        self.call(Call::SetVisibility(v));
        let s = &self.stack;
        if let Some(code) = s.visibility_err.get() {
            return Err(StackError::new(code));
        }
        // BTM's view follows, and clears the limited-discoverable bit unless "limited" (never).
        let mut scan = s.scan.get();
        scan.disc_mode = u16::from(v == Visibility::Discoverable) * 2;
        scan.conn_mode = u16::from(v != Visibility::Hidden);
        s.scan.set(scan);
        Ok(())
    }

    fn remove_all_bonds(&self) {
        self.call(Call::RemoveBonds);
    }

    fn local_addr(&self) -> [u8; 6] {
        self.stack.local.get()
    }

    fn cod(&self) -> Option<u32> {
        self.stack.cod.get()
    }

    fn set_cod(&self) -> Result<(), StackError> {
        self.call(Call::SetCod);
        let s = &self.stack;
        if let Some(code) = s.set_cod_err.get() {
            return Err(StackError::new(code));
        }
        let mut scan = s.scan.get();
        scan.cod = COD_VALUE;
        s.scan.set(scan);
        Ok(())
    }
}

impl StackQuirks for FakePlatform {
    fn post(&self, op: QuirkOp) -> bool {
        let queued = self.stack.post_ok.get();
        self.call(Call::Post { op, queued });
        if queued {
            self.stack.push(Pending::Quirk(op));
        }
        queued
    }

    fn set_default_policy(&self, policy: u16) {
        self.call(Call::SetDefaultPolicy(policy));
    }

    fn set_peer_sniff(&self, allow: bool, peer: [u8; 6]) {
        self.call(Call::SetPeerSniff { allow, peer });
    }

    fn pm_quiet(&self, peer: [u8; 6]) -> bool {
        self.call(Call::PmQuiet(peer));
        true
    }

    fn pm_state(&self, _peer: [u8; 6]) -> PmState {
        self.stack.pm.get()
    }

    fn force_active(&self, _peer: [u8; 6]) -> bool {
        self.call(Call::ForceActive);
        self.stack.force_active_ok.get()
    }

    fn clear_congested(&self) -> bool {
        self.call(Call::ClearCongested);
        self.stack.congested.replace(false)
    }

    fn hid_state(&self) -> HidState {
        self.stack.hid.get()
    }

    fn l2c_state(&self, _peer: [u8; 6]) -> L2cState {
        self.stack.l2c.get()
    }

    fn reset_hid_flags_if_idle(&self) -> bool {
        self.call(Call::ResetHidFlagsIfIdle);
        true
    }

    fn pm_repair(&self, _peer: [u8; 6]) -> bool {
        self.call(Call::PmRepair);
        self.stack.pm_stale.get()
    }

    fn acl_disconnect(&self, _peer: [u8; 6]) -> bool {
        self.call(Call::AclDisconnect);
        let s = &self.stack;
        let ok = s.acl_disconnect_ok.get();
        if ok && !s.acl_silent.get() {
            // The stack reports the close afterwards, as for any disconnect (the Switch's reason 0x13).
            s.push(Pending::Hid {
                after_us: 5_000,
                ev: OwnedHid::Close {
                    conn: ConnState::Disconnected,
                },
            });
            s.push(Pending::Gap {
                after_us: 5_500,
                ev: GapEvent::AclDisconnected { reason: 0x116 },
            });
        }
        ok
    }

    fn mark_peer_authenticated(&self, peer: [u8; 6]) {
        self.call(Call::MarkAuthenticated(peer));
    }

    fn hci_command(&self, opcode: u16, params: &[u8]) -> bool {
        self.call(Call::Hci {
            opcode,
            params: params.to_vec(),
        });
        let ok = self.stack.hci_ok.get();
        if ok {
            self.stack.push(Pending::Hci {
                opcode,
                params: params.to_vec(),
            });
        }
        ok
    }

    fn scan_state(&self) -> ScanState {
        self.stack.scan.get()
    }

    fn debug_set_congested(&self) {
        self.stack.congested.set(true);
    }

    fn debug_pm_pending(&self, _peer: [u8; 6]) {}
}

impl System for FakePlatform {
    fn restart(&self) {
        self.call(Call::Restart);
    }

    fn reset_reason(&self) -> u8 {
        self.reset_reason.get()
    }

    fn delay_ms(&self, ms: u32) {
        self.call(Call::Delay(ms));
    }

    fn wake_mgr(&self) {
        self.call(Call::WakeMgr);
        self.wake_mgr.set(true);
    }

    fn wake_send(&self) {
        self.call(Call::WakeSend);
        self.wake_send.set(true);
    }

    fn trace(&self, on: bool) {
        self.call(Call::Trace(on));
    }
}
