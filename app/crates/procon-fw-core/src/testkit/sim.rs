//! A deterministic scheduler around a `Bridge<FakePlatform>`: it plays the part of the firmware's
//! tasks and of the timer, with a virtual clock, so a scenario is a script of events and an exact list of
//! what the bridge did (docs/V2-DESIGN.md 3.12.3).
//!
//! What it models, from `bt_hid.c`:
//!
//! - **Tasks.** The send task runs [`Bridge::send_step`] in a loop and blocks on a notification; the
//!   manager task runs [`Bridge::mgr_poll`] every 200 ms (counted from the end of its last pass) or at
//!   once when woken; the status task runs [`Bridge::status_tick`] every second. They start when the HID
//!   app registers (`start_tasks`), as in C.
//! - **The timer.** `Wait { timer_us, bound_ms }` arms a one-shot (re-armed on every wait, stopped
//!   after a send) and a bounded notification wait.
//! - **Latencies.** A wake-up reaches the task `wake_latency_us` (plus jitter) later; a send-complete
//!   event arrives `send_event_after_us` after the call; a posted BTC operation runs 300 µs later.
//! - **Restart.** The first `restart` call halts the simulation, as a reboot would.
//!
//! One thread, no wall clock: the same script gives the same log, byte for byte.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::string::String;
use std::vec::Vec;

use crate::bridge::{Bridge, BridgeConfig, BtUp, SendStep};
use crate::hal::{ConnState, GapEvent, QuirkOp};
use crate::info::FirmwareIdentity;
use crate::report::ProInput;
use crate::tunables::Tunables;

use super::platform::{Ctx, FakePlatform, OwnedHid, Pending};
use super::switch::{FakeSwitch, IDLE_RUMBLE};

/// The host's BD address the scenarios pair with.
pub const SWITCH_ADDR: [u8; 6] = [0x48, 0xF1, 0xEB, 0x11, 0x22, 0x33];
/// The controller's own BD address.
pub const OWN_ADDR: [u8; 6] = [0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21];

/// The configuration of the firmware 0.4.0 test build of the scenarios S01..S15 (section 4.4 of the
/// design): every tunable at its default but `host_idle_ms = 0`, so the PC counts as always present and
/// the firmware pages and stays connected without INPUT, as 0.4.0 did, and `cfg_allow_sniff = 0` (always
/// active, the 0.4.0 and 0.5.0 default; the default of 0.5.1 is auto). They test the link logic, not the
/// host-presence rule; [`standby_config`] (the real defaults) does that, and [`auto_config`] the sniff
/// default.
pub fn test_config() -> BridgeConfig {
    BridgeConfig {
        tunables: Tunables {
            host_idle_ms: 0,
            cfg_allow_sniff: 0,
            ..Tunables::DEFAULT
        },
        identity: FirmwareIdentity::rust([0, 4, 0], "esp32-devkit", "8950b84"),
        version_text: "0.4.0",
        chip_revision: 301,
        debug_log: false,
    }
}

/// The configuration of a release build: every tunable at its default, so the host-presence rule is on
/// (`host_idle_ms` 2000): standby until INPUT arrives, standby again 2 s after it stops.
pub fn standby_config() -> BridgeConfig {
    BridgeConfig {
        tunables: Tunables::DEFAULT,
        ..test_config()
    }
}

/// [`test_config`] with the default of firmware 0.5.1 for key 0x04: auto (`cfg_allow_sniff = 2`).
pub fn auto_config() -> BridgeConfig {
    BridgeConfig {
        tunables: Tunables {
            cfg_allow_sniff: 2,
            ..test_config().tunables
        },
        ..test_config()
    }
}

/// How the simulated tasks and the stack are slow.
#[derive(Debug, Clone, Copy)]
pub struct SimOpts {
    /// Notification to task run (the C measurements: 50 to 150 µs).
    pub wake_latency_us: i64,
    /// Added at random, 0..=this, to every latency.
    pub jitter_us: i64,
    pub seed: u64,
}

impl Default for SimOpts {
    fn default() -> Self {
        Self {
            wake_latency_us: 80,
            jitter_us: 0,
            seed: 0x5EED_1234_ABCD_EF01,
        }
    }
}

enum Ev {
    Input([u8; 45]),
    Command(u8),
    Config(u8, u16),
    Hid(OwnedHid),
    Gap(GapEvent),
    Quirk(QuirkOp),
    Hci { opcode: u16 },
    SendRun,
    SendTimer(u64),
    SendBound(u64),
    MgrRun,
    MgrTick(u64),
    StatusTick,
}

/// The scheduler. `bridge` is public: a scenario reads the state queries and the platform's logs. It is
/// shared (`Rc`) so that a probe of the platform ([`FakePlatform::set_probe`]) can hold a `Weak` handle and
/// run another task of the firmware at a chosen point, as the second core does.
pub struct Sim {
    pub bridge: Rc<Bridge<FakePlatform>>,
    opts: SimOpts,
    q: BTreeMap<(i64, u64), Ev>,
    seq: u64,
    rng: u64,
    tasks_started: bool,
    halted: bool,
    restarts_seen: usize,
    send_timer_gen: u64,
    send_bound_gen: u64,
    send_waiting: bool,
    send_run_queued: bool,
    mgr_gen: u64,
    mgr_run_queued: bool,
    inputs: u32,
    /// The time of every manager pass.
    pub mgr_passes: Vec<i64>,
    /// Every `Wait` the send task was told: `(time, timer_us, bound_ms, effective_gap_ms)`.
    pub waits: Vec<(i64, u32, u32, u32)>,
}

impl Sim {
    pub fn new() -> Self {
        Self::with(test_config(), SimOpts::default())
    }

    /// The scenarios of the sniff default of 0.5.1: key 0x04 = 2 ([`auto_config`]).
    pub fn auto() -> Self {
        Self::with(auto_config(), SimOpts::default())
    }

    /// A simulation of a release build: the host-presence rule is on ([`standby_config`]).
    pub fn standby() -> Self {
        Self::with(standby_config(), SimOpts::default())
    }

    pub fn with(cfg: BridgeConfig, opts: SimOpts) -> Self {
        Self {
            bridge: Rc::new(Bridge::new(FakePlatform::new(), cfg)),
            opts,
            q: BTreeMap::new(),
            seq: 0,
            rng: opts.seed,
            tasks_started: false,
            halted: false,
            restarts_seen: 0,
            send_timer_gen: 0,
            send_bound_gen: 0,
            send_waiting: false,
            send_run_queued: false,
            mgr_gen: 0,
            mgr_run_queued: false,
            inputs: 0,
            mgr_passes: Vec::new(),
            waits: Vec::new(),
        }
    }

    /// The platform (clock, host, stack, store).
    pub fn p(&self) -> &FakePlatform {
        self.bridge.platform()
    }

    /// The virtual time, µs.
    pub fn now(&self) -> i64 {
        self.p().clock.get()
    }

    /// The firmware restarted: nothing runs any more.
    pub fn halted(&self) -> bool {
        self.halted
    }

    /// The LOG texts so far.
    pub fn logs(&self) -> Vec<String> {
        self.p().host.log_texts()
    }

    fn rand(&mut self, below: i64) -> i64 {
        if below <= 0 {
            return 0;
        }
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as i64 % below
    }

    fn lat(&mut self, base: i64) -> i64 {
        let j = self.opts.jitter_us;
        base + self.rand(j + 1)
    }

    fn schedule(&mut self, t: i64, ev: Ev) {
        self.seq += 1;
        self.q.insert((t, self.seq), ev);
    }

    // ---- scripting ----

    pub fn input_at(&mut self, t_us: i64, payload: [u8; 45]) {
        self.schedule(t_us, Ev::Input(payload));
    }

    /// An INPUT frame of a pad at rest, `k` makes the frames differ.
    pub fn pad_payload(k: u32) -> [u8; 45] {
        let mut p = ProInput::neutral().to_payload();
        p[3] = k as u8;
        p
    }

    /// A pad: one INPUT frame every `period_us` from `from_us` (inclusive) to `to_us`, each at its slot
    /// plus or minus `jitter_us` at random (the slots do not drift).
    pub fn pad(&mut self, from_us: i64, to_us: i64, period_us: i64, jitter_us: i64) {
        self.pad_with(from_us, to_us, period_us, jitter_us, Self::pad_payload);
    }

    /// Like [`pad`](Self::pad), with the payload of frame `k` from `payload`.
    pub fn pad_with(
        &mut self,
        from_us: i64,
        to_us: i64,
        period_us: i64,
        jitter_us: i64,
        payload: impl Fn(u32) -> [u8; 45],
    ) {
        let mut k = 0i64;
        loop {
            let slot = from_us + k * period_us;
            if slot > to_us {
                break;
            }
            let j = if jitter_us > 0 {
                self.rand(2 * jitter_us + 1) - jitter_us
            } else {
                0
            };
            let n = self.inputs;
            self.inputs += 1;
            self.schedule((slot + j).max(self.now()), Ev::Input(payload(n)));
            k += 1;
        }
    }

    pub fn command_at(&mut self, t_us: i64, command: u8) {
        self.schedule(t_us, Ev::Command(command));
    }

    pub fn config_at(&mut self, t_us: i64, key: u8, value: u16) {
        self.schedule(t_us, Ev::Config(key, value));
    }

    /// A HID event of the stack, `after_us` from now.
    pub fn hid(&mut self, after_us: i64, ev: OwnedHid) {
        let t = self.now() + after_us;
        self.schedule(t, Ev::Hid(ev));
    }

    /// A GAP event of the stack, `after_us` from now.
    pub fn gap(&mut self, after_us: i64, ev: GapEvent) {
        let t = self.now() + after_us;
        self.schedule(t, Ev::Gap(ev));
    }

    /// The Switch opens the HID link (or answers our page): `ESP_HIDD_OPEN_EVT` with success.
    pub fn switch_opens(&mut self, after_us: i64, addr: [u8; 6]) {
        self.hid(
            after_us,
            OwnedHid::Open {
                status: 0,
                conn: ConnState::Connected,
                addr,
            },
        );
    }

    /// An output report 0x01 from the Switch, `after_us` from now.
    pub fn switch_sub(&mut self, after_us: i64, packet: u8, sub: u8, args: &[u8]) {
        self.hid(
            after_us,
            OwnedHid::IntrData {
                report_id: 0x01,
                data: FakeSwitch::output_01(packet, IDLE_RUMBLE, sub, args),
            },
        );
    }

    /// The handshake script of a Switch 2, one subcommand every `spacing_us`, the first
    /// `first_after_us` from now. Returns the time of the last one.
    pub fn switch_handshake(&mut self, first_after_us: i64, spacing_us: i64) -> i64 {
        let mut t = first_after_us;
        for (n, (sub, args)) in FakeSwitch::handshake().into_iter().enumerate() {
            self.switch_sub(t, n as u8, sub, &args);
            t += spacing_us;
        }
        self.now() + t - spacing_us
    }

    // ---- boot ----

    /// Boot up to the HID app registered, with the first INPUT possible: `load_settings`, `boot`,
    /// `bt_started`, then `RegisterApp` 1 ms later. With a stored host the bridge reconnects (state 2),
    /// without it starts pairing (state 1).
    pub fn boot(&mut self) {
        let p = self.p();
        p.set_ctx(Ctx::Boot);
        self.bridge.load_settings();
        self.bridge.boot();
        let up = BtUp {
            actual_addr: self.p().stack.local.get(),
            wanted_addr: self.p().stack.local.get(),
            sleep_err: 0,
            power_err: 0,
            power_min: 4,
            power_max: 7,
            power_p9: 7,
            auth_hook: true,
            debug_host: None,
        };
        self.bridge.bt_started(&up);
        self.after_dispatch();
        self.hid(1_000, OwnedHid::RegisterApp { status: 0 });
    }

    /// Boot whose Bluetooth start has not finished (`early`: the PC's first frames arrive while the stack
    /// is still coming up) or failed (`!early`: the platform logged `bluetooth start failed 0x..`).
    /// `bt_started` is never called, so there is no stack task to post to and the HID app never registers.
    pub fn boot_without_bt(&mut self, early: bool) {
        let p = self.p();
        p.set_ctx(Ctx::Boot);
        self.bridge.load_settings();
        self.bridge.boot();
        if !early {
            self.bridge
                .log(format_args!("bluetooth start failed 0x{:x}", 0x103));
        }
        self.after_dispatch();
    }

    /// The first run of a Switch 2 pairing: boot, the Switch pairs and opens the link, the handshake
    /// runs, the stream starts. Runs until streaming.
    pub fn pair_and_stream(&mut self) {
        self.pair_and_stream_with(60_000_000, Self::pad_payload);
    }

    /// [`pair_and_stream`](Self::pair_and_stream) with the pad running until `pad_for_us` after the
    /// link opens (250 Hz, 200 µs jitter) and its frames from `payload`.
    pub fn pair_and_stream_with(&mut self, pad_for_us: i64, payload: impl Fn(u32) -> [u8; 45]) {
        self.boot();
        self.run_for_ms(10);
        self.gap(
            0,
            GapEvent::AuthComplete {
                status: 0,
                addr: SWITCH_ADDR,
            },
        );
        self.switch_opens(1_000, SWITCH_ADDR);
        let t0 = self.now();
        self.pad_with(t0 + 2_000, t0 + pad_for_us, 4_000, 200, payload);
        let last = self.switch_handshake(300_000, 30_000);
        self.run_until(last + 500_000);
    }

    // ---- running ----

    pub fn run_for_ms(&mut self, ms: i64) {
        self.run_for(ms * 1000);
    }

    pub fn run_for(&mut self, us: i64) {
        let t = self.now() + us;
        self.run_until(t);
    }

    /// Run every event up to and including `t_us`, then set the clock to `t_us`.
    pub fn run_until(&mut self, t_us: i64) {
        while !self.halted {
            let Some((&key, _)) = self.q.iter().next() else {
                break;
            };
            if key.0 > t_us {
                break;
            }
            let Some(ev) = self.q.remove(&key) else {
                break;
            };
            self.p().clock.set(key.0.max(self.now()));
            self.dispatch(ev);
        }
        if !self.halted {
            self.p().clock.set(t_us.max(self.now()));
        }
    }

    /// Run until `done` is true, at most `limit_us`. Returns whether it became true.
    pub fn run_until_true(&mut self, limit_us: i64, mut done: impl FnMut(&Self) -> bool) -> bool {
        let end = self.now() + limit_us;
        while self.now() < end && !self.halted {
            if done(self) {
                return true;
            }
            self.run_for(1_000);
        }
        done(self)
    }

    fn dispatch(&mut self, ev: Ev) {
        match ev {
            Ev::Input(payload) => {
                self.p().set_ctx(Ctx::Rx);
                self.bridge.on_input(&payload);
                self.bridge.on_input_end();
            }
            Ev::Command(c) => {
                self.p().set_ctx(Ctx::Rx);
                self.bridge.on_command(c);
            }
            Ev::Config(k, v) => {
                self.p().set_ctx(Ctx::Rx);
                self.bridge.on_config(k, v);
            }
            Ev::Hid(h) => {
                if matches!(h, OwnedHid::RegisterApp { status: 0 }) && !self.tasks_started {
                    self.start_tasks();
                }
                self.p().set_ctx(Ctx::Btc);
                self.bridge.on_hid_event(h.as_event());
            }
            Ev::Gap(g) => {
                self.p().set_ctx(Ctx::Btc);
                self.bridge.on_gap_event(g);
            }
            Ev::Quirk(op) => {
                self.p().set_ctx(Ctx::Btc);
                self.bridge.run_quirk(op);
            }
            Ev::Hci { opcode } => {
                self.p().set_ctx(Ctx::Btc);
                // Read Scan Enable: what the controller is told to do (bit 0 inquiry scan, bit 1 page scan).
                let v = self.p().stack.scan.get();
                let scan = [u8::from(v.disc_mode != 0) | (u8::from(v.conn_mode != 0) << 1)];
                let params: &[u8] = match opcode {
                    0x0C19 => &scan,
                    0x0C38 => &[0x01],
                    0x0C39 => &[0x01, 0x33, 0x8B, 0x9E],
                    0x0C23 => &[0x08, 0x25, 0x00],
                    _ => &[],
                };
                self.bridge.on_hci_result(opcode, 0, params);
            }
            Ev::SendRun => self.run_send_task(),
            Ev::SendTimer(gen) => {
                if gen == self.send_timer_gen {
                    self.notify_send();
                }
            }
            Ev::SendBound(gen) => {
                if gen == self.send_bound_gen && self.send_waiting {
                    self.run_send_task();
                }
            }
            Ev::MgrRun => self.run_mgr(),
            Ev::MgrTick(gen) => {
                if gen == self.mgr_gen {
                    self.run_mgr();
                }
            }
            Ev::StatusTick => {
                self.p().set_ctx(Ctx::Status);
                self.bridge.status_tick();
                let t = self.now() + 1_000_000;
                self.schedule(t, Ev::StatusTick);
            }
        }
        self.after_dispatch();
    }

    /// `start_tasks`: the manager and status tasks start; the send task waits for a connection.
    fn start_tasks(&mut self) {
        self.tasks_started = true;
        self.send_waiting = true;
        let now = self.now();
        self.mgr_gen += 1;
        let gen = self.mgr_gen;
        self.schedule(now + 200_000, Ev::MgrTick(gen));
        self.schedule(now + 1_000_000, Ev::StatusTick);
    }

    fn after_dispatch(&mut self) {
        let restarts = self.p().restarts();
        if restarts > self.restarts_seen {
            self.restarts_seen = restarts;
            self.halted = true;
            self.q.clear();
            return;
        }
        let pend = self.p().stack.take_pending();
        let now = self.now();
        for p in pend {
            match p {
                Pending::Hid { after_us, ev } => {
                    let d = self.lat(after_us);
                    self.schedule(now + d, Ev::Hid(ev));
                }
                Pending::Gap { after_us, ev } => {
                    let d = self.lat(after_us);
                    self.schedule(now + d, Ev::Gap(ev));
                }
                Pending::Quirk(op) => {
                    let d = self.lat(300);
                    self.schedule(now + d, Ev::Quirk(op));
                }
                Pending::Hci { opcode, .. } => {
                    let d = self.lat(1_000);
                    self.schedule(now + d, Ev::Hci { opcode });
                }
                Pending::WakeSend => self.notify_send(),
                Pending::WakeMgr => self.notify_mgr(),
            }
        }
        let (ws, wm) = self.p().take_wakes();
        if ws {
            self.notify_send();
        }
        if wm {
            self.notify_mgr();
        }
    }

    fn notify_send(&mut self) {
        if !self.tasks_started || self.send_run_queued {
            return;
        }
        self.send_run_queued = true;
        let d = self.lat(self.opts.wake_latency_us);
        let t = self.now() + d;
        self.schedule(t, Ev::SendRun);
    }

    fn notify_mgr(&mut self) {
        if !self.tasks_started || self.mgr_run_queued {
            return;
        }
        self.mgr_run_queued = true;
        let d = self.lat(self.opts.wake_latency_us);
        let t = self.now() + d;
        self.schedule(t, Ev::MgrRun);
    }

    fn run_mgr(&mut self) {
        self.mgr_run_queued = false;
        self.p().set_ctx(Ctx::Mgr);
        self.mgr_passes.push(self.now());
        self.bridge.mgr_poll();
        self.mgr_gen += 1;
        let gen = self.mgr_gen;
        let t = self.now() + 200_000;
        self.schedule(t, Ev::MgrTick(gen));
    }

    fn run_send_task(&mut self) {
        self.send_run_queued = false;
        self.send_waiting = false;
        self.p().set_ctx(Ctx::Send);
        let mut spins = 0;
        loop {
            match self.bridge.send_step() {
                SendStep::Idle => {
                    self.send_waiting = true;
                    self.send_bound_gen += 1;
                    break;
                }
                SendStep::Wait { timer_us, bound_ms } => {
                    self.send_waiting = true;
                    self.send_timer_gen += 1;
                    self.send_bound_gen += 1;
                    let now = self.now();
                    self.waits
                        .push((now, timer_us, bound_ms, self.bridge.effective_gap_ms()));
                    let (tg, bg) = (self.send_timer_gen, self.send_bound_gen);
                    let d = self.lat(0);
                    self.schedule(now + i64::from(timer_us) + d, Ev::SendTimer(tg));
                    self.schedule(now + i64::from(bound_ms) * 1000, Ev::SendBound(bg));
                    break;
                }
                SendStep::Sent => {
                    self.send_timer_gen += 1; // esp_timer_stop
                    spins += 1;
                    assert!(spins < 16, "the send task spins at {} us", self.now());
                }
            }
        }
    }
}

impl Default for Sim {
    fn default() -> Self {
        Self::new()
    }
}
