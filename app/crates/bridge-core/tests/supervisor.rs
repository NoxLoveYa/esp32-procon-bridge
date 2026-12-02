//! The supervisor against fakes: a scripted ESP32 on `FakeSerial`, a `FakeHid` pad, a virtual clock and a
//! hand-driven `Pump` (design section 12.1 "Supervisor integration"). Nothing opens a COM port.
//!
//! The rig moves virtual time in small steps. The RX thread is the real one (`rx::spawn_rx` over the fake
//! reader); after each step the rig waits until it has taken every byte the fake ESP32 sent, so a reply the
//! fake sent "at once" is seen at once.
//!
//! Ports of the Python bridge's tests: pairing (6), CONFIG (3), dispatch, ping/RTT and the RX stream are
//! here and in `tests/link.rs`, `src/rx.rs`, `src/pairing.rs`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bridge_core::hid::{Bus, HidEntry};
use bridge_core::io::{Clock, MonotonicClock};
use bridge_core::pump::Pump;
use bridge_core::settings::Settings;
use bridge_core::state::{
    BridgeEvent, BridgeState, Command, ConfigReply, FlashJob, FlashProgress, FlashRunner,
    FlashStage, LinkProblemKind, Phase,
};
use bridge_core::supervisor::{
    Bridge, BridgeDeps, BridgeOptions, InputHost, Supervisor, ThreadHost,
};
use bridge_core::sys::PriorityPref;
use bridge_core::telemetry::{input_channel, SupervisorEnds};
use bridge_core::testkit::fake_hid::FakeHid;
use bridge_core::testkit::fake_serial::{FakeInfo, FakeLinks, FakePorts, FakeSerial, SharedHid};
use bridge_core::testkit::VirtualClock;
use procon_boards::DeviceFacts;
use procon_protocol::{Stats, CMD_INFO, CMD_STATUS, T_COMMAND, T_STATS};

// ------------------------------------------------------------------ the rig

/// The input side with a pump the test steps by hand.
struct TestHost {
    clock: Arc<VirtualClock>,
    pump: Arc<Mutex<Option<Pump>>>,
}

impl InputHost for TestHost {
    fn start(&mut self) -> Result<(SupervisorEnds, Vec<String>), String> {
        let (ends, sup) = input_channel();
        *self.pump.lock().unwrap() = Some(Pump::new(self.clock.clone(), ends));
        Ok((sup, Vec::new()))
    }

    fn stop(&mut self) {
        if let Some(mut p) = self.pump.lock().unwrap().take() {
            p.shutdown();
        }
    }

    fn sync(&mut self) {
        if let Some(p) = self.pump.lock().unwrap().as_mut() {
            p.step();
        }
    }
}

fn ds_entry(path: &str) -> HidEntry {
    HidEntry {
        path: path.to_string(),
        vid: 0x054C,
        pid: 0x0CE6,
        product: Some("Wireless Controller".to_string()),
        manufacturer: Some("Sony".to_string()),
        usage_page: 1,
        usage: 5,
        bus: Bus::Usb,
    }
}

struct Rig {
    clock: Arc<VirtualClock>,
    sup: Supervisor,
    pump: Arc<Mutex<Option<Pump>>>,
    events: Arc<Mutex<Vec<BridgeEvent>>>,
    ports: FakePorts,
    links: FakeLinks,
    hid: SharedHid,
    esps: Vec<FakeSerial>,
}

impl Rig {
    fn new() -> Rig {
        Rig::with(Settings::default(), BridgeOptions::default(), None)
    }

    fn with(settings: Settings, opts: BridgeOptions, flasher: Option<Arc<dyn FlashRunner>>) -> Rig {
        let clock = Arc::new(VirtualClock::new());
        let pump = Arc::new(Mutex::new(None));
        let events = Arc::new(Mutex::new(Vec::new()));
        let (ports, links, hid) = (FakePorts::new(), FakeLinks::new(), SharedHid::new());
        let sink_events = Arc::clone(&events);
        let deps = BridgeDeps {
            clock: clock.clone(),
            hid: Box::new(hid.clone()),
            ports: Box::new(ports.clone()),
            links: Box::new(links.clone()),
            host: Box::new(TestHost {
                clock: clock.clone(),
                pump: Arc::clone(&pump),
            }),
        };
        let sup = Supervisor::new(
            settings,
            Arc::new(move |e| sink_events.lock().unwrap().push(e)),
            flasher,
            opts,
            deps,
        );
        Rig {
            clock,
            sup,
            pump,
            events,
            ports,
            links,
            hid,
            esps: Vec::new(),
        }
    }

    /// A booted ESP32 behind `name`, plugged in.
    fn board(&mut self, name: &str) -> FakeSerial {
        let esp = FakeSerial::new(self.clock.clone()).attach(&self.clock);
        self.plug_board(name, &esp);
        esp
    }

    fn plug_board(&mut self, name: &str, esp: &FakeSerial) {
        self.ports.plug(FakePorts::cp210x(name));
        self.links.attach(name, esp);
        self.esps.push(esp.clone());
    }

    /// A pad that reports every 4 ms from `delay` on and stays plugged in.
    fn pad(&mut self, path: &str, delay: f64) -> FakeHid {
        let start = self.clock.now() + delay;
        let times: Vec<f64> = (0..30_000).map(|i| start + 0.004 * i as f64).collect();
        let dev = FakeHid::new(&self.clock, times).end(f64::INFINITY);
        self.hid.plug(ds_entry(path), &dev);
        dev
    }

    fn cmd(&mut self, c: Command) {
        self.sup.handle(c);
    }

    fn start(&mut self) {
        self.cmd(Command::Start);
    }

    /// Move virtual time on by about `dt`. With a pad attached time passes inside the pad's reads (the fake
    /// pad advances the clock while it waits for a report, like the real wait), so the pump consumes
    /// reports at the pad's own rate; without one the clock is advanced directly.
    fn step(&mut self, dt: f64) {
        let end = self.clock.now() + dt;
        let mut advanced = false;
        {
            let mut guard = self.pump.lock().unwrap();
            if let Some(p) = guard.as_mut() {
                while p.has_pad() && self.clock.now() < end {
                    p.step();
                    advanced = true;
                }
            }
        }
        if !advanced {
            self.clock.advance(dt);
        }
        for e in &self.esps {
            e.settle_rx();
        }
        self.sup.tick();
        if let Some(p) = self.pump.lock().unwrap().as_mut() {
            p.step(); // applies what the tick queued: control frames, hand-offs
        }
        for e in &self.esps {
            e.settle_rx();
        }
        // real threads (RX, the flash worker) get a moment
        std::thread::sleep(Duration::from_micros(200));
    }

    fn run(&mut self, seconds: f64) {
        let end = self.clock.now() + seconds;
        while self.clock.now() < end {
            self.step(0.01);
        }
    }

    /// Step until `cond` holds, at most `limit` virtual seconds; `true` when it held.
    fn run_until(&mut self, limit: f64, cond: impl Fn(&Rig) -> bool) -> bool {
        let end = self.clock.now() + limit;
        while self.clock.now() < end {
            if cond(self) {
                return true;
            }
            self.step(0.01);
        }
        cond(self)
    }

    fn state(&self) -> BridgeState {
        self.sup.state()
    }

    fn phase(&self) -> Phase {
        self.state().phase
    }

    fn logs(&self) -> Vec<String> {
        self.sup.log_lines().into_iter().map(|l| l.text).collect()
    }

    fn has_log(&self, needle: &str) -> bool {
        self.logs().iter().any(|l| l.contains(needle))
    }

    fn events(&self) -> Vec<BridgeEvent> {
        self.events.lock().unwrap().clone()
    }
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

// ------------------------------------------------------------- start / find

#[test]
fn nothing_runs_until_start_and_the_state_says_stopped() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    rig.pad("pad1", 0.0);
    rig.run(3.0);
    let s = rig.state();
    assert_eq!((s.running, s.phase), (false, Phase::Stopped));
    assert_eq!(
        rig.links.open_count("COM5"),
        0,
        "no port is opened while stopped"
    );
    assert!(
        rig.hid.opened().is_empty(),
        "no pad is opened while stopped"
    );
    assert_eq!(esp.frames().len(), 0);
}

#[test]
fn a_board_that_runs_the_firmware_takes_the_bridge_to_ready_and_its_port_is_remembered() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::Ready));
    let s = rig.state();
    let e = s.esp.expect("esp");
    assert_eq!(e.port, "COM5");
    assert_eq!(e.status.map(|s| s.state), Some(3));
    assert!(s.link_problem.is_none());
    assert_eq!(s.candidates.ports.len(), 1);
    assert_eq!(s.candidates.ports[0].name, "COM5");
    assert_eq!(
        esp.status_requests(),
        1,
        "one COMMAND 0x02 is enough: the board answers at once"
    );
    assert_eq!(
        esp.frames_of(T_COMMAND).len(),
        2,
        "nothing but the status request and, once the firmware runs, one INFO request (it answers at once)"
    );
    assert_eq!(esp.info_requests(), 1);
    // the settings the shell stores now name the port
    let saved = rig.events().into_iter().rev().find_map(|e| match e {
        BridgeEvent::Settings(s) => Some(s),
        _ => None,
    });
    let last = saved
        .expect("Settings event")
        .devices
        .last_port
        .expect("last_port");
    assert_eq!(
        (last.name.as_str(), last.vid, last.pid),
        ("COM5", Some(0x10C4), Some(0xEA60))
    );
    assert!(rig.has_log("serial: COM5 open at 921600 baud"));
    assert!(rig.has_log("bridge: start"));
}

#[test]
fn a_pad_and_a_board_make_the_bridge_stream_input_frames() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    let pad = rig.pad("pad1", 0.05);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Streaming));
    rig.run(1.0);
    let s = rig.state();
    let c = s.controller.expect("controller");
    assert_eq!((c.vid, c.pid), (0x054C, 0x0CE6));
    assert!(c.name.starts_with("054C:0CE6"));
    assert!(
        esp.input_count() > 100,
        "{} INPUT frames",
        esp.input_count()
    );
    assert!(pad.reports_read() > 100);
    assert!(rig.has_log("controller: 054C:0CE6"), "{:?}", rig.logs());
    assert_eq!(s.candidates.pads.len(), 1);
}

#[test]
fn the_page_gets_live_frames_only_while_the_window_is_visible() {
    let mut rig = Rig::new();
    rig.board("COM5");
    rig.pad("pad1", 0.0);
    rig.start();
    rig.run(1.0);
    let lives = |r: &Rig| {
        r.events()
            .iter()
            .filter(|e| matches!(e, BridgeEvent::Live(_)))
            .count()
    };
    assert_eq!(lives(&rig), 0, "hidden: no live events");
    rig.cmd(Command::UiVisible(true));
    rig.run(1.0);
    let n = lives(&rig);
    assert!(
        (20..=36).contains(&n),
        "about 30 Hz for one second, got {n}"
    );
    let frame = rig
        .events()
        .into_iter()
        .rev()
        .find_map(|e| match e {
            BridgeEvent::Live(f) => Some(f),
            _ => None,
        })
        .unwrap();
    assert_eq!(frame.sw.ls, [2048, 2048], "a resting stick");
    assert!(
        frame.pad_hz > 200.0 && frame.pad_hz < 300.0,
        "{}",
        frame.pad_hz
    );
    assert_eq!(frame.raw, None);
    rig.cmd(Command::SetRawReport(true));
    rig.run(0.2);
    let raw = rig
        .events()
        .into_iter()
        .rev()
        .find_map(|e| match e {
            BridgeEvent::Live(f) => f.raw,
            _ => None,
        })
        .expect("raw hex while the raw view is open");
    assert!(raw.len() >= 20 && raw.bytes().all(|b| b.is_ascii_hexdigit()));
    rig.cmd(Command::UiVisible(false));
    let before = lives(&rig);
    rig.run(0.5);
    assert_eq!(lives(&rig), before, "hidden again: no live events");
}

/// Drive the supervisor the way its thread does: a tick on the 30 Hz grid, each woken a little late (the wait
/// is quantised by the timer resolution; the fake pad moves virtual time in 4 ms reads) and each costing some
/// time. Returns how many `live` events the next `seconds` produced.
fn live_count(rig: &mut Rig, seconds: f64, late: impl Fn(u32) -> f64, work: f64) -> usize {
    use bridge_core::supervisor::{TickGrid, TICK_SECS};
    let lives = |r: &Rig| {
        r.events()
            .iter()
            .filter(|e| matches!(e, BridgeEvent::Live(_)))
            .count()
    };
    let before = lives(rig);
    let end = rig.clock.now() + seconds;
    let mut grid = TickGrid::new(TICK_SECS, rig.clock.now());
    let mut n = 0;
    while rig.clock.now() < end {
        let wait = grid.wait(rig.clock.now()).as_secs_f64();
        n += 1;
        rig.step(wait + late(n) + work);
        grid.advance(rig.clock.now());
    }
    lives(rig) - before
}

#[test]
fn live_events_run_at_30_hz_whatever_the_wake_up_lateness() {
    // 30 Hz plus or minus one event over ten seconds, for a wake-up that is on time, one that is up to a
    // millisecond late (a 1 ms timer), and one that is up to 15 ms late (the default 15.6 ms timer)
    type Late = fn(u32) -> f64;
    let cases: [(&str, Late, f64); 3] = [
        ("on time", |_| 0.0, 0.0),
        (
            "0..1 ms late, 0.5 ms of work",
            |n| f64::from(n * 7 % 11) / 10.0 * 1e-3,
            0.5e-3,
        ),
        ("0..15 ms late", |n| f64::from(n * 7 % 16) * 1e-3, 0.5e-3),
    ];
    for (name, late, work) in cases {
        let mut rig = Rig::new();
        rig.board("COM5");
        rig.pad("pad1", 0.0);
        rig.start();
        rig.run(1.0);
        rig.cmd(Command::UiVisible(true));
        let seen = live_count(&mut rig, 10.0, late, work);
        assert!(
            (299..=301).contains(&seen),
            "{name}: {seen} live events in 10 s, wanted 300 +- 1"
        );
    }
}

#[test]
fn ping_runs_only_while_the_window_is_visible_or_measuring_in_the_background() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    rig.pad("pad1", 0.0);
    rig.start();
    rig.run(1.5);
    assert_eq!(esp.ping_count(), 0, "nobody is looking: no PING");
    rig.cmd(Command::UiVisible(true));
    rig.run(1.0);
    let visible = esp.ping_count();
    assert!((8..=12).contains(&visible), "every 100 ms: {visible}");
    rig.cmd(Command::UiVisible(false));
    rig.run(0.2);
    let after = esp.ping_count();
    rig.run(1.0);
    assert_eq!(esp.ping_count(), after, "hidden again: PING stops");

    // background measuring: on from the start
    let mut s = Settings::default();
    s.app.measure_in_background = true;
    let mut rig = Rig::with(s, BridgeOptions::default(), None);
    let esp = rig.board("COM5");
    rig.pad("pad1", 0.0);
    rig.start();
    rig.run(1.5);
    assert!(esp.ping_count() >= 8);
}

#[test]
fn the_omega_receiver_in_pc_mode_gets_a_hint_and_is_not_opened() {
    let mut rig = Rig::new();
    rig.hid.plug(
        HidEntry {
            path: "omega-pc".into(),
            vid: 0x1B1C,
            pid: 0x3A2A,
            product: Some("SCUF Receiver".into()),
            manufacturer: Some("Corsair".into()),
            usage_page: 1,
            usage: 5,
            bus: Bus::Usb,
        },
        &FakeHid::new(&rig.clock, vec![]),
    );
    rig.start();
    rig.run(1.5);
    let s = rig.state();
    assert!(s.controller.is_none());
    assert!(
        s.controller_hint.as_deref().unwrap().contains("PC mode"),
        "{:?}",
        s.controller_hint
    );
    assert!(rig.hid.opened().is_empty());
}

#[test]
fn a_controller_another_program_holds_is_explained_not_hidden() {
    let mut rig = Rig::new();
    rig.pad("pad1", 0.0);
    rig.hid.set_unopenable("pad1");
    rig.start();
    rig.run(1.5);
    let s = rig.state();
    assert!(s.controller.is_none());
    assert!(
        s.controller_hint
            .as_deref()
            .unwrap()
            .contains("cannot be opened"),
        "{:?}",
        s.controller_hint
    );
}

// ------------------------------------------------------------ reconnection

#[test]
fn a_lost_link_reconnects_by_itself_and_streaming_resumes() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    rig.pad("pad1", 0.0);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Streaming));
    assert_eq!(rig.links.open_count("COM5"), 1);

    esp.unplug(); // the board is pulled out
    assert!(rig.run_until(2.0, |r| r.state().link_problem.is_some()
        || r.phase() != Phase::Streaming));
    assert!(esp.closed_by_pc(), "the dead port is closed");
    let p = rig.state().link_problem.expect("a problem is shown");
    assert_eq!(p.kind, LinkProblemKind::Lost);
    assert!(rig.has_log("reconnecting to COM5"), "{:?}", rig.logs());

    // replugged: a new board on the same port
    let esp2 = FakeSerial::new(rig.clock.clone()).attach(&rig.clock);
    rig.plug_board("COM5", &esp2);
    assert!(
        rig.run_until(8.0, |r| r.phase() == Phase::Streaming),
        "{:?}",
        rig.state()
    );
    assert_eq!(rig.links.open_count("COM5"), 2);
    rig.run(0.5);
    assert!(esp2.input_count() > 50, "INPUT flows to the new board");
    assert!(rig.state().link_problem.is_none());
}

#[test]
fn a_write_failure_on_the_input_thread_is_a_lost_link_too() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    rig.pad("pad1", 0.0);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Streaming));
    esp.fail_writes("device removed"); // reads still work: only the pump notices
    assert!(rig.run_until(3.0, |r| r.has_log("reconnecting to COM5")));
    let esp2 = FakeSerial::new(rig.clock.clone()).attach(&rig.clock);
    rig.plug_board("COM5", &esp2);
    assert!(rig.run_until(8.0, |r| r.phase() == Phase::Streaming));
    assert_eq!(rig.links.open_count("COM5"), 2);
}

#[test]
fn a_pad_that_returns_is_taken_again_without_touching_the_link() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    // a pad that unplugs itself 1.5 s from now; its entry leaves the list a little before
    let start = rig.clock.now() + 0.05;
    let times: Vec<f64> = (0..250).map(|i| start + 0.004 * i as f64).collect();
    let dev = FakeHid::new(&rig.clock, times).end(start + 1.5);
    rig.hid.plug(ds_entry("pad1"), &dev);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Streaming));
    rig.hid.unplug("pad1");
    assert!(
        rig.run_until(5.0, |r| r.state().controller.is_none()),
        "the pad went away"
    );
    assert!(rig.has_log("controller lost"), "{:?}", rig.logs());
    assert_eq!(
        rig.phase(),
        Phase::Ready,
        "the link stays: status and settings still work"
    );
    let reads_after_loss = esp.input_count();
    rig.run(1.2);
    assert_eq!(rig.phase(), Phase::Ready);
    assert_eq!(esp.input_count(), reads_after_loss, "no pad, no INPUT");

    // it comes back (a new device on the same path)
    rig.pad("pad1", 0.0);
    assert!(
        rig.run_until(5.0, |r| r.phase() == Phase::Streaming),
        "{:?}",
        rig.state()
    );
    assert_eq!(
        rig.links.open_count("COM5"),
        1,
        "the board was never reopened"
    );
    rig.run(0.5);
    assert!(esp.input_count() > reads_after_loss + 50);
}

#[test]
fn a_port_another_program_holds_is_reported_retried_every_2_s_and_recovers() {
    let mut rig = Rig::new();
    let esp = FakeSerial::new(rig.clock.clone()).attach(&rig.clock);
    rig.ports.plug(FakePorts::cp210x("COM5"));
    rig.esps.push(esp.clone());
    rig.links.set_busy("COM5");
    rig.start();
    assert!(rig.run_until(1.0, |r| r.state().link_problem.is_some()));
    let p = rig.state().link_problem.unwrap();
    assert_eq!(p.kind, LinkProblemKind::PortBusy);
    assert!(
        p.message.contains("COM5") && p.message.contains("another program"),
        "{}",
        p.message
    );
    assert_eq!(rig.phase(), Phase::Searching);
    rig.run(6.5);
    let opens = rig.links.open_count("COM5");
    assert!(
        (3..=5).contains(&opens),
        "a retry every 2 s: {opens} opens in ~7 s"
    );
    assert_eq!(
        rig.state().link_problem.map(|p| p.kind),
        Some(LinkProblemKind::PortBusy)
    );

    rig.links.attach("COM5", &esp); // the other program let go
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Ready));
    assert!(
        rig.state().link_problem.is_none(),
        "the problem clears once the board answers"
    );
}

#[test]
fn a_board_plugged_in_later_is_found_within_the_poll_and_faster_after_a_hot_plug_event() {
    // polling alone: found within 2 s
    let mut rig = Rig::new();
    rig.start();
    rig.run(1.0);
    assert_eq!(rig.phase(), Phase::Searching);
    assert!(rig.state().candidates.ports.is_empty());
    rig.board("COM5");
    let t0 = rig.clock.now();
    assert!(rig.run_until(4.0, |r| r.phase() == Phase::Ready));
    assert!(rig.clock.now() - t0 > 0.0);

    // with the event: within the 250 ms rescan
    let mut rig = Rig::new();
    rig.start();
    rig.run(1.0);
    rig.board("COM6");
    rig.cmd(Command::DevicesChanged);
    let t0 = rig.clock.now();
    assert!(
        rig.run_until(1.0, |r| r.links.open_count("COM6") >= 1),
        "opened after the event"
    );
    assert!(rig.clock.now() - t0 < 0.6, "{}", rig.clock.now() - t0);
}

#[test]
fn several_candidate_ports_need_a_choice_and_selecting_one_opens_it_and_saves_the_choice() {
    let mut rig = Rig::new();
    let a = FakeSerial::new(rig.clock.clone()).attach(&rig.clock);
    let b = FakeSerial::new(rig.clock.clone()).attach(&rig.clock);
    rig.plug_board("COM5", &a);
    rig.plug_board("COM7", &b);
    rig.start();
    rig.run(3.0);
    assert_eq!(
        rig.links.open_count("COM5") + rig.links.open_count("COM7"),
        0,
        "it does not guess"
    );
    assert_eq!(rig.phase(), Phase::Searching);
    assert_eq!(rig.state().candidates.ports.len(), 2);
    assert!(rig.has_log("several USB-serial ports"), "{:?}", rig.logs());

    rig.cmd(Command::SelectPort(Some("COM7".into())));
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::Ready));
    assert_eq!(rig.state().esp.unwrap().port, "COM7");
    let saved = rig.events().into_iter().rev().find_map(|e| match e {
        BridgeEvent::Settings(s) if s.devices.port.is_some() => Some(s),
        _ => None,
    });
    assert_eq!(saved.unwrap().devices.port.as_deref(), Some("COM7"));
}

#[test]
fn changing_the_selected_port_while_connected_moves_the_link() {
    let mut rig = Rig::new();
    let a = FakeSerial::new(rig.clock.clone()).attach(&rig.clock);
    let b = FakeSerial::new(rig.clock.clone()).attach(&rig.clock);
    rig.plug_board("COM5", &a);
    rig.plug_board("COM7", &b);
    rig.cmd(Command::SelectPort(Some("COM5".into())));
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::Ready));
    rig.cmd(Command::SelectPort(Some("COM7".into())));
    assert!(rig.run_until(5.0, |r| r.state().esp.is_some_and(|e| e.port == "COM7")));
    assert!(a.closed_by_pc(), "the old port was released");
}

// ------------------------------------------------------------ stop and start

#[test]
fn stop_releases_the_pad_and_the_port_and_start_takes_them_again() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    let pad = rig.pad("pad1", 0.0);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Streaming));
    rig.cmd(Command::Stop);
    rig.run(0.1);
    let s = rig.state();
    assert_eq!((s.running, s.phase), (false, Phase::Stopped));
    assert!(s.controller.is_none() && s.esp.is_none());
    assert!(
        esp.closed_by_pc(),
        "the COM port is closed: other tools can use it"
    );
    assert!(
        rig.pump.lock().unwrap().is_none(),
        "the input thread is gone"
    );
    let frames = esp.input_count();
    rig.run(1.0);
    assert_eq!(esp.input_count(), frames, "nothing is sent after a stop");
    let _ = pad;

    rig.cmd(Command::Start);
    let pad2 = rig.pad("pad1", 0.0);
    assert!(
        rig.run_until(6.0, |r| r.phase() == Phase::Streaming),
        "{:?}",
        rig.state()
    );
    assert_eq!(rig.links.open_count("COM5"), 2);
    let _ = pad2;
}

#[test]
fn stopping_the_bridge_stops_the_motors() {
    let mut rig = Rig::new();
    let esp = FakeSerial::new(rig.clock.clone())
        .state(4, 1)
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    let pad = rig.pad("pad1", 0.0);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Streaming));
    // the ESP32 is in the streaming state: the Switch's rumble reaches the motors
    esp.send_rumble([0x00, 0x01, 0x40, 0x40 + 50]);
    rig.run(0.5);
    assert!(
        pad.rumble_writes().iter().any(|(l, r)| *l > 0 || *r > 0),
        "{:?}",
        pad.rumble_writes()
    );
    rig.cmd(Command::Stop);
    rig.run(0.1);
    assert_eq!(
        pad.rumble_writes().last(),
        Some(&(0, 0)),
        "motors zeroed on stop"
    );
}

#[test]
fn pair_while_stopped_starts_the_bridge() {
    let mut rig = Rig::new();
    let esp = FakeSerial::new(rig.clock.clone())
        .attach(&rig.clock)
        .pairs_on(1);
    rig.plug_board("COM5", &esp);
    rig.cmd(Command::Pair);
    assert!(rig.state().running);
    assert!(rig.run_until(10.0, |r| r.state().pairing.step
        == bridge_core::pairing::PairStep::Discoverable));
}

// ------------------------------------------------------------------ pairing
//
// Ports of the six pairing tests of the Python bridge's tests against the whole supervisor.

fn pair_step(r: &Rig) -> bridge_core::pairing::PairStep {
    r.state().pairing.step
}

#[test]
fn pair_waits_for_the_first_status_then_repeats_until_pairing() {
    use bridge_core::pairing::PairStep::*;
    let mut rig = Rig::new();
    let esp = FakeSerial::new(rig.clock.clone())
        .boots_in(1.2)
        .pairs_on(3)
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    rig.start();
    rig.cmd(Command::Pair);
    assert!(rig.run_until(20.0, |r| pair_step(r) == Discoverable));
    let sends = esp.pair_sends();
    assert_eq!(sends.len(), 3);
    let first_status = 1000.0 + 1.2;
    assert!(
        sends[0] >= first_status - 1e-9,
        "never before the first STATUS: {sends:?}"
    );
    for w in sends.windows(2) {
        assert!(near(w[1] - w[0], 0.5, 0.03), "{sends:?}");
    }
    assert!(rig
        .state()
        .pairing
        .message
        .unwrap()
        .contains("Change Grip/Order"));
    assert!(rig.has_log("pairing confirmed"));
}

#[test]
fn pair_confirms_when_already_discoverable() {
    use bridge_core::pairing::PairStep::*;
    let mut rig = Rig::new();
    let esp = FakeSerial::new(rig.clock.clone())
        .boots_in(0.3)
        .state(1, 0)
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    rig.start();
    rig.cmd(Command::Pair);
    assert!(rig.run_until(20.0, |r| pair_step(r) == Discoverable));
    // confirmed by the next periodic STATUS (1 s later), so the command went out twice
    assert_eq!(esp.pair_sends().len(), 2);
}

#[test]
fn pair_times_out_when_the_esp32_never_enters_pairing() {
    use bridge_core::pairing::PairStep::*;
    let mut rig = Rig::new();
    let esp = FakeSerial::new(rig.clock.clone())
        .boots_in(0.2)
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    rig.start();
    rig.run(0.5);
    let start = rig.clock.now();
    rig.cmd(Command::Pair);
    assert!(rig.run_until(30.0, |r| pair_step(r) == Failed));
    let took = rig.clock.now() - start;
    assert!((10.0..=12.5).contains(&took), "{took}");
    assert!(esp.pair_sends().len() >= 15, "{}", esp.pair_sends().len());
    assert!(rig
        .state()
        .pairing
        .message
        .unwrap()
        .contains("NOT confirmed"));
    assert!(rig.has_log("NOT confirmed"));
}

#[test]
fn pair_times_out_without_any_status() {
    use bridge_core::pairing::PairStep::*;
    let mut rig = Rig::new();
    let esp = FakeSerial::new(rig.clock.clone())
        .silent()
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    rig.start();
    let start = rig.clock.now();
    rig.cmd(Command::Pair);
    assert!(rig.run_until(30.0, |r| pair_step(r) == Failed));
    let took = rig.clock.now() - start;
    assert!((10.0..=10.2).contains(&took), "{took}");
    assert_eq!(
        esp.pair_sends().len(),
        0,
        "no pairing command without a STATUS"
    );
    assert!(rig
        .state()
        .pairing
        .message
        .unwrap()
        .contains("no STATUS frame"));
    rig.run(0.5);
    // and the link says why: a USB-serial chip answers, the firmware does not
    assert_eq!(
        rig.state().link_problem.map(|p| p.kind),
        Some(LinkProblemKind::NoFirmwareAnswer)
    );
}

#[test]
fn pair_pending_stays_set_until_confirmed_and_resumes_when_the_link_reconnects() {
    use bridge_core::pairing::PairStep::*;
    let opts = BridgeOptions {
        pair_retry: true,
        ..BridgeOptions::default()
    };
    let mut rig = Rig::with(Settings::default(), opts, None);
    let esp = FakeSerial::new(rig.clock.clone())
        .boots_in(0.2)
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    rig.start();
    rig.cmd(Command::Pair);
    assert!(rig.run_until(30.0, |r| pair_step(r) == Failed));
    assert!(rig.state().pairing.message.unwrap().contains("Will retry"));
    // the link drops and a better board comes back on the same port
    esp.unplug();
    let esp2 = FakeSerial::new(rig.clock.clone())
        .boots_in(0.2)
        .pairs_on(1)
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp2);
    assert!(
        rig.run_until(20.0, |r| pair_step(r) == Discoverable),
        "{:?}",
        rig.state().pairing
    );
    assert_eq!(esp2.pair_sends().len(), 1);
}

#[test]
fn without_the_pair_command_only_status_and_info_requests_are_ever_sent() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    rig.start();
    rig.run(3.0);
    let cmds = esp.frames_of(T_COMMAND);
    assert_eq!(cmds.len(), 2);
    assert_eq!(cmds[0].payload, [CMD_STATUS]);
    assert_eq!(cmds[1].payload, [CMD_INFO], "asked once, answered at once");
    assert!(esp.pair_sends().is_empty());
}

#[test]
fn cancelling_clears_the_pairing_screen_and_a_done_pairing_follows_the_switch() {
    use bridge_core::pairing::PairStep::*;
    let mut rig = Rig::new();
    let esp = FakeSerial::new(rig.clock.clone())
        .pairs_on(1)
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    rig.start();
    rig.cmd(Command::Pair);
    assert!(rig.run_until(10.0, |r| pair_step(r) == Discoverable));
    rig.cmd(Command::CancelPair);
    assert_eq!(pair_step(&rig), Idle);

    rig.cmd(Command::Pair);
    assert!(rig.run_until(10.0, |r| pair_step(r) == Discoverable));
    esp.script(|s| {
        s.state = 2;
    });
    esp.send_status(2, 0);
    assert!(rig.run_until(2.0, |r| pair_step(r) == Connecting));
    esp.send_status(4, 0x01);
    assert!(rig.run_until(2.0, |r| pair_step(r) == Done));
    assert_eq!(rig.state().esp.unwrap().status.map(|s| s.leds), Some(1));
}

// ------------------------------------------------------------------- CONFIG

fn settings_with(keys: &[(&str, u16)]) -> Settings {
    let mut s = Settings::default();
    for (k, v) in keys {
        s.set_esp(k, *v).unwrap();
    }
    s
}

#[test]
fn config_is_sent_in_key_order_after_the_first_status_and_the_replies_are_counted() {
    let mut rig = Rig::with(
        settings_with(&[("gyro", 2), ("gap", 8), ("mode", 1)]),
        BridgeOptions::default(),
        None,
    );
    let esp = FakeSerial::new(rig.clock.clone())
        .boots_in(0.4)
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.has_log("CONFIG:")));
    assert_eq!(esp.config_frames(), [(1, 8), (2, 1), (3, 2)]);
    let first_config = esp.frames_of(procon_protocol::T_CONFIG)[0].time();
    assert!(
        first_config >= 1000.0 + 0.4 - 1e-9,
        "never before the first STATUS"
    );
    assert!(
        rig.has_log("CONFIG: 3 frame(s) sent, 3 `cfg` replies"),
        "{:?}",
        rig.logs()
    );
    let cfg = rig.state().config;
    assert_eq!(cfg[0].key, "gap");
    assert_eq!(
        (cfg[0].desired, cfg[0].reply),
        (Some(8), Some(ConfigReply::Applied))
    );
    assert_eq!(
        cfg[3].desired, None,
        "sniff was never set: the firmware default stands"
    );
    assert_eq!(cfg[3].reply, None);
    assert!(rig.has_log("[esp32]") || rig.logs().iter().any(|l| l.starts_with("cfg 0x01=8")));
}

#[test]
fn a_firmware_that_does_not_answer_config_is_reported_after_1_5_s() {
    let mut rig = Rig::with(settings_with(&[("gap", 8)]), BridgeOptions::default(), None);
    let esp = FakeSerial::new(rig.clock.clone())
        .no_config_replies()
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    rig.start();
    assert!(rig.run_until(3.0, |_| !esp.config_frames().is_empty()));
    let sent_at = rig.clock.now();
    rig.run(1.3);
    assert!(!rig.has_log("CONFIG:"), "still waiting at +1.3 s");
    assert!(rig.run_until(0.6, |r| r.has_log("CONFIG:")));
    let waited = rig.clock.now() - sent_at;
    assert!((1.4..=1.7).contains(&waited), "{waited}");
    assert!(rig.has_log("0 `cfg` replies"), "{:?}", rig.logs());
    assert!(rig.has_log("firmware too old, or the reply was lost"));
    assert_eq!(rig.state().config[0].reply, Some(ConfigReply::NoReply));
}

#[test]
fn a_rejected_key_shows_as_rejected() {
    // 0xFF 0x00 style: the fake rejects a value outside the table's range; use the raw frame path
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::Ready));
    esp.send_log("cfg 0x02 rejected");
    rig.run(0.2);
    let cfg = rig.state().config;
    assert_eq!(cfg[1].key, "mode");
    assert_eq!(cfg[1].reply, Some(ConfigReply::Rejected));
}

#[test]
fn an_older_firmware_rejects_sniff_auto_and_the_board_shows_it_refused() {
    // Firmware before 0.5.1 takes sniff 0 and 1: 2 (auto) is out of its range. The reply is the plain
    // `cfg 0x04 rejected`, and the state says so; the other keys the same board applied.
    let mut rig = Rig::with(
        settings_with(&[("gap", 8), ("sniff", 2)]),
        BridgeOptions::default(),
        None,
    );
    let esp = FakeSerial::new(rig.clock.clone())
        .without_sniff_auto()
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.has_log("CONFIG:")));
    assert_eq!(esp.config_frames(), [(1, 8), (4, 2)]);
    let cfg = rig.state().config;
    assert_eq!(cfg[0].reply, Some(ConfigReply::Applied));
    assert_eq!(cfg[3].key, "sniff");
    assert_eq!(
        (cfg[3].desired, cfg[3].reply),
        (Some(2), Some(ConfigReply::Rejected))
    );

    // The same setting on a 0.5.1 board is applied.
    let mut rig = Rig::with(
        settings_with(&[("sniff", 2)]),
        BridgeOptions::default(),
        None,
    );
    let esp = FakeSerial::new(rig.clock.clone()).attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.has_log("CONFIG:")));
    assert_eq!(rig.state().config[3].reply, Some(ConfigReply::Applied));
}

#[test]
fn no_status_means_no_config_a_no_firmware_problem_and_a_slower_ask() {
    let mut rig = Rig::with(settings_with(&[("gap", 8)]), BridgeOptions::default(), None);
    let esp = FakeSerial::new(rig.clock.clone())
        .silent()
        .attach(&rig.clock);
    rig.plug_board("COM5", &esp);
    rig.start();
    rig.run(9.5);
    assert!(
        rig.state().link_problem.is_none(),
        "not yet: the board has 10 s"
    );
    let asks_first_10s = esp.status_requests();
    assert!(
        (18..=21).contains(&asks_first_10s),
        "every 500 ms: {asks_first_10s}"
    );
    rig.run(1.0);
    let p = rig.state().link_problem.expect("no firmware answer");
    assert_eq!(p.kind, LinkProblemKind::NoFirmwareAnswer);
    assert!(p.message.contains("no bridge firmware"));
    assert_eq!(rig.phase(), Phase::LinkOpen, "the port stays open");
    rig.run(10.0);
    let more = esp.status_requests() - asks_first_10s;
    assert!((2..=4).contains(&more), "every 5 s after that: {more}");
    assert!(
        esp.config_frames().is_empty(),
        "settings are not sent to a board that says nothing"
    );

    // it wakes up late (the user tapped EN): the problem goes and CONFIG follows
    esp.script(|s| s.silent = false);
    assert!(rig.run_until(8.0, |r| r.phase() == Phase::Ready));
    assert!(rig.state().link_problem.is_none());
    assert!(rig.run_until(3.0, |_| !esp.config_frames().is_empty()));
}

#[test]
fn a_live_settings_change_sends_only_what_changed_and_a_reset_goes_first() {
    let mut rig = Rig::with(
        settings_with(&[("gap", 8), ("mode", 1)]),
        BridgeOptions::default(),
        None,
    );
    let esp = rig.board("COM5");
    rig.start();
    assert!(rig.run_until(5.0, |r| r.has_log("CONFIG:")));
    assert_eq!(esp.config_frames(), [(1, 8), (2, 1)]);

    // gap changes, mode stays: one frame
    let mut s = rig.sup.settings().clone();
    s.set_esp("gap", 12).unwrap();
    rig.cmd(Command::ApplySettings(Box::new(s.clone())));
    rig.run(2.0);
    assert_eq!(esp.config_frames()[2..], [(1, 12)]);

    // a new key is added: only that one
    s.set_esp("gyro", 0).unwrap();
    rig.cmd(Command::ApplySettings(Box::new(s.clone())));
    rig.run(2.0);
    assert_eq!(esp.config_frames()[3..], [(3, 0)]);

    // mode goes back to the firmware default: RESET, then what is still set
    s.unset_esp("mode");
    rig.cmd(Command::ApplySettings(Box::new(s)));
    rig.run(2.0);
    assert_eq!(esp.config_frames()[4..], [(0xFF, 0), (1, 12), (3, 0)]);
}

#[test]
fn reset_esp_config_sends_the_reset_and_forgets_the_keys() {
    let mut rig = Rig::with(settings_with(&[("gap", 8)]), BridgeOptions::default(), None);
    let esp = rig.board("COM5");
    rig.start();
    assert!(rig.run_until(5.0, |r| r.has_log("CONFIG:")));
    rig.cmd(Command::ResetEspConfig);
    rig.run(2.0);
    assert_eq!(esp.config_frames().last(), Some(&(0xFF, 0)));
    assert!(rig.sup.settings().esp.is_empty());
    let saved = rig.events().into_iter().rev().find_map(|e| match e {
        BridgeEvent::Settings(s) => Some(s),
        _ => None,
    });
    assert!(
        saved.unwrap().esp.is_empty(),
        "the shell is told to store the cleared keys"
    );
    assert_eq!(rig.state().config[0].desired, None);
}

#[test]
fn the_mapping_settings_reach_the_input_thread_live() {
    let mut rig = Rig::new();
    rig.board("COM5");
    rig.pad("pad1", 0.0);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Streaming));
    let mut s = rig.sup.settings().clone();
    s.mapping.layout = bridge_core::Layout::Label;
    s.mapping.deadzone = 0.2;
    s.mapping.rumble = false;
    rig.cmd(Command::ApplySettings(Box::new(s)));
    rig.run(0.2);
    // the controller card follows the rumble wish
    assert_eq!(rig.state().controller.map(|c| c.rumble), Some(false));
}

// --------------------------------------------------------------- telemetry

#[test]
fn a_24_byte_stats_frame_warns_once_and_marks_the_firmware_outdated_until_a_good_one_arrives() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::Ready));
    for _ in 0..3 {
        esp.send_frame(T_STATS, &[0; 24]);
    }
    rig.run(0.3);
    let warnings = rig
        .logs()
        .iter()
        .filter(|l| l.contains("STATS frame of 24 bytes ignored"))
        .count();
    assert_eq!(warnings, 1, "{:?}", rig.logs());
    assert!(rig.logs().iter().any(|l| l.contains("reflash")));
    assert!(rig.state().esp.unwrap().firmware_outdated);

    let stats = Stats {
        accepted: 250,
        refused: 3,
        inputs: 251,
        wait_avg_us: 310,
        wait_max_us: 1200,
        enq_avg_us: 2100,
        enq_max_us: 4100,
        sniff_slots: 0,
        gap_ms: 8,
        mode: 1,
        gyro: 2,
        allow_sniff: 1,
        eff_gap_ms: 32,
    };
    esp.send_stats(&stats);
    rig.run(0.3);
    let s = rig.state();
    assert!(!s.esp.unwrap().firmware_outdated);
    assert_eq!(s.eff_gap_ms, Some(32));
    assert_eq!(s.config[0].reported, Some(8));
    assert_eq!(s.config[1].reported, Some(1));
    assert_eq!(s.config[3].reported, Some(1));
}

#[test]
fn the_boot_line_tells_the_firmware_version_and_esp32_log_lines_reach_the_log() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::Ready));
    assert_eq!(
        rig.state().esp.unwrap().firmware,
        None,
        "unknown until the board restarts"
    );
    esp.send_log("procon-bridge 0.2.0 boot, reset reason 1");
    esp.send_log("bt: connected");
    rig.run(0.3);
    assert_eq!(rig.state().esp.unwrap().firmware.as_deref(), Some("0.2.0"));
    let lines = rig.sup.log_lines();
    assert!(lines
        .iter()
        .any(|l| l.source == bridge_core::state::LogSource::Esp32 && l.text == "bt: connected"));
    // the state line of the Switch, the way the Python bridge prints it
    assert!(
        lines.iter().any(|l| l
            .text
            .starts_with("state: connected (handshake)   player LEDs [----] (0x00)")),
        "{lines:?}"
    );
}

#[test]
fn the_log_ring_keeps_the_last_500_lines_for_a_window_that_opens_late() {
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::Ready));
    // a burst per tick at most: the RX event ring holds 256 between two ticks
    for burst in 0..7 {
        for i in 0..100 {
            esp.send_log(&format!("line {}", burst * 100 + i));
        }
        rig.run(0.05);
    }
    rig.run(0.5);
    let lines = rig.sup.log_lines();
    assert_eq!(lines.len(), 500);
    assert_eq!(lines.last().unwrap().text, "line 699");
    assert_eq!(lines[0].text, "line 200");
    assert!(lines.windows(2).all(|w| w[0].t <= w[1].t), "oldest first");
    // and the page got them in batches, at most 4 per second
    let batches = rig
        .events()
        .iter()
        .filter(|e| matches!(e, BridgeEvent::Log(_)))
        .count();
    assert!(
        batches <= (rig.clock.now() - 1000.0) as usize * 4 + 4,
        "{batches} batches"
    );
}

#[test]
fn latency_seconds_carry_the_pad_rate_and_the_summary_text_matches_python() {
    let mut s = Settings::default();
    s.app.measure_in_background = true;
    let opts = BridgeOptions {
        latency_text: true,
        ..BridgeOptions::default()
    };
    let mut rig = Rig::with(s, opts, None);
    rig.board("COM5");
    rig.pad("pad1", 0.0);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Streaming));
    rig.run(4.0);
    let seconds: Vec<_> = rig
        .events()
        .into_iter()
        .filter_map(|e| match e {
            BridgeEvent::Latency(l) => Some(l),
            _ => None,
        })
        .collect();
    assert!(seconds.len() >= 4, "{}", seconds.len());
    let last = seconds.last().unwrap();
    assert!(
        last.pad_rate > 200.0 && last.pad_rate < 260.0,
        "{}",
        last.pad_rate
    );
    assert!(last.pc_ms.is_some() && last.interval_ms.is_some());
    assert!(
        last.rtt_ms.is_some(),
        "PING/PONG runs while measuring in the background"
    );
    assert!(
        last.est_ms.is_none(),
        "no STATS from the fake yet: est is n/a"
    );
    // the Python line, header first
    let lines: Vec<String> = rig
        .events()
        .into_iter()
        .filter_map(|e| match e {
            BridgeEvent::LatencyLine(l) => Some(l),
            _ => None,
        })
        .collect();
    assert!(
        lines[0].starts_with("latency: one line per second."),
        "{}",
        lines[0]
    );
    assert!(lines[1].starts_with("[  1s] | pad "), "{}", lines[1]);
    assert!(lines.iter().any(|l| l.contains("| rtt avg ")), "{lines:?}");
    assert!(
        lines
            .iter()
            .all(|l| !l.starts_with('[') || l.contains("| esp no STATS")),
        "{lines:?}"
    );
    let summary = rig.sup.latency_summary();
    assert!(
        summary[0].starts_with("--- latency summary,"),
        "{summary:?}"
    );
    assert!(summary.iter().any(|l| l.starts_with("pad reports: ")));
    assert!(summary.iter().any(|l| l.starts_with("serial RTT: ")));
    assert!(summary.iter().any(|l| l.starts_with("pc processing: avg ")));
    // the summary can be taken while running without eating the next second
    let n = rig.sup.latency_stats().total.proc.len();
    let again = rig.sup.latency_summary();
    assert_eq!(again.len(), summary.len());
    assert_eq!(rig.sup.latency_stats().total.proc.len(), n);

    rig.cmd(Command::ResetLatency);
    assert_eq!(rig.sup.latency_stats().total.proc.len(), 0);
    assert!(rig
        .sup
        .latency_summary()
        .iter()
        .any(|l| l == "pad reports: none"));
}

#[test]
fn the_summary_history_is_bounded_so_a_tray_app_can_run_for_days() {
    let mut rig = Rig::new();
    rig.board("COM5");
    rig.pad("pad1", 0.0);
    rig.sup.set_summary_cap(400);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Streaming));
    rig.run(8.0); // about 2000 reports
    assert!(rig.has_log("latency summary restarted"), "{:?}", rig.logs());
    let held = rig.sup.latency_stats().total.proc.len();
    assert!(held <= 400 + 300, "{held} reports kept");
    // the summary still works after a restart
    assert!(rig.sup.latency_summary()[0].starts_with("--- latency summary,"));
}

// --------------------------------------------------------------------- flash

struct FakeRunner {
    esp: Mutex<Option<FakeSerial>>,
    fail: bool,
    /// `(port, the COM port was already closed, what the job says)` per call.
    calls: Mutex<Vec<(String, bool, String)>>,
    /// What `detect` answers; `None` = "this build cannot read the chip" (the trait's default).
    detect_answer: Mutex<Option<Result<DeviceFacts, String>>>,
    /// `(port, the COM port was already closed)` per `detect` call.
    detects: Mutex<Vec<(String, bool)>>,
}

impl FakeRunner {
    fn new(fail: bool) -> Arc<FakeRunner> {
        Arc::new(FakeRunner {
            esp: Mutex::new(None),
            fail,
            calls: Mutex::new(Vec::new()),
            detect_answer: Mutex::new(None),
            detects: Mutex::new(Vec::new()),
        })
    }

    fn set_esp(&self, esp: &FakeSerial) {
        *self.esp.lock().unwrap() = Some(esp.clone());
    }

    fn answer_detect(&self, answer: Result<DeviceFacts, String>) {
        *self.detect_answer.lock().unwrap() = Some(answer);
    }
}

impl FlashRunner for FakeRunner {
    fn detect(&self, port: &str) -> Result<DeviceFacts, String> {
        let closed = self
            .esp
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|e| e.closed_by_pc());
        self.detects
            .lock()
            .unwrap()
            .push((port.to_string(), closed));
        match self.detect_answer.lock().unwrap().clone() {
            Some(answer) => answer,
            None => Err("this build cannot read the chip of the board".to_string()),
        }
    }

    fn flash(
        &self,
        port: &str,
        job: &FlashJob,
        progress: &mut dyn FnMut(FlashProgress),
    ) -> Result<(), String> {
        let what = job
            .payload
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_default();
        let closed = self
            .esp
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|e| e.closed_by_pc());
        self.calls
            .lock()
            .unwrap()
            .push((port.to_string(), closed, what));
        progress(FlashProgress::stage(FlashStage::Connecting));
        progress(FlashProgress {
            stage: FlashStage::Writing,
            segment: Some("firmware.bin".into()),
            done: 50,
            total: 100,
            message: None,
        });
        if self.fail {
            Err("sync failed: hold BOOT, tap EN, release BOOT, then retry".to_string())
        } else {
            progress(FlashProgress::stage(FlashStage::Done));
            Ok(())
        }
    }
}

#[test]
fn flashing_releases_the_port_first_reports_progress_and_reopens_the_link_after() {
    let runner = FakeRunner::new(false);
    let mut rig = Rig::with(
        Settings::default(),
        BridgeOptions::default(),
        Some(runner.clone()),
    );
    let esp = rig.board("COM5");
    runner.set_esp(&esp);
    rig.pad("pad1", 0.0);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Streaming));
    assert_eq!(rig.links.open_count("COM5"), 1);

    rig.cmd(Command::Flash(FlashJob::new(
        "bundled".to_string(),
        "bundled 0.2.0",
    )));
    assert_eq!(rig.phase(), Phase::Flashing);
    assert!(
        rig.run_until(3.0, |r| r.phase() != Phase::Flashing),
        "the job finishes"
    );
    let calls = runner.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "COM5");
    assert!(calls[0].1, "the COM port was closed before the flasher ran");
    assert_eq!(calls[0].2, "bundled");
    let stages: Vec<FlashStage> = rig
        .events()
        .into_iter()
        .filter_map(|e| match e {
            BridgeEvent::Flash(p) => Some(p.stage),
            _ => None,
        })
        .collect();
    assert_eq!(
        stages,
        [
            FlashStage::Connecting,
            FlashStage::Writing,
            FlashStage::Done
        ]
    );
    assert!(rig.has_log("flash: done"));
    // the board reboots; the bridge reopens the port by itself and streams again
    assert!(
        rig.run_until(8.0, |r| r.phase() == Phase::Streaming),
        "{:?}",
        rig.state()
    );
    assert_eq!(rig.links.open_count("COM5"), 2);
    // the boot LOG then names the new version
    esp.send_log("procon-bridge 0.3.0 boot, reset reason 1");
    rig.run(0.3);
    assert_eq!(rig.state().esp.unwrap().firmware.as_deref(), Some("0.3.0"));
}

#[test]
fn a_failed_flash_reports_the_runner_error_and_the_bridge_recovers() {
    let runner = FakeRunner::new(true);
    let mut rig = Rig::with(
        Settings::default(),
        BridgeOptions::default(),
        Some(runner.clone()),
    );
    let esp = rig.board("COM5");
    runner.set_esp(&esp);
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::Ready));
    rig.cmd(Command::Flash(FlashJob::new(
        "bundled".to_string(),
        "bundled",
    )));
    assert!(rig.run_until(3.0, |r| r.phase() != Phase::Flashing));
    let last = rig
        .events()
        .into_iter()
        .rev()
        .find_map(|e| match e {
            BridgeEvent::Flash(p) => Some(p),
            _ => None,
        })
        .unwrap();
    assert_eq!(last.stage, FlashStage::Error);
    assert!(last.message.unwrap().contains("hold BOOT"));
    assert!(rig.has_log("flash failed"));
    assert!(
        rig.run_until(8.0, |r| r.phase() == Phase::Ready),
        "the link comes back"
    );
}

#[test]
fn flashing_works_while_the_bridge_is_stopped_and_without_a_runner_it_says_so() {
    // stopped bridge: the port is found from the list
    let runner = FakeRunner::new(false);
    let mut rig = Rig::with(
        Settings::default(),
        BridgeOptions::default(),
        Some(runner.clone()),
    );
    let esp = rig.board("COM5");
    runner.set_esp(&esp);
    rig.cmd(Command::Flash(FlashJob::new("x".to_string(), "x")));
    assert!(rig.run_until(2.0, |r| {
        runner.calls.lock().unwrap().len() == 1 && r.phase() != Phase::Flashing
    }));
    assert_eq!(runner.calls.lock().unwrap()[0].0, "COM5");
    assert_eq!(rig.phase(), Phase::Stopped);

    // a build without a flasher
    let mut rig = Rig::new();
    rig.cmd(Command::Flash(FlashJob::new("x".to_string(), "x")));
    let last = rig.events().into_iter().rev().find_map(|e| match e {
        BridgeEvent::Flash(p) => Some(p),
        _ => None,
    });
    assert_eq!(last.unwrap().stage, FlashStage::Error);
}

// ------------------------------------------------- INFO, board, detection

/// The two chips of the design's messages: a classic dual-core ESP32 and an ESP32-S3.
fn facts(chip: &str, features: &[&str]) -> DeviceFacts {
    DeviceFacts {
        chip: chip.to_string(),
        revision: Some((3, 1)),
        flash_size: Some(4 << 20),
        features: features.iter().map(|s| (*s).to_string()).collect(),
        mac: Some("7c:bb:8a:13:d7:20".to_string()),
        crystal_mhz: Some(40),
    }
}

fn esp32_facts() -> DeviceFacts {
    facts("esp32", &["WiFi", "BT", "Dual Core", "240MHz"])
}

fn s3_facts() -> DeviceFacts {
    facts("esp32s3", &["WiFi", "BLE", "Dual Core", "240MHz"])
}

const S3_MESSAGE: &str =
    "ESP32-S3 has Bluetooth LE only, not Bluetooth Classic, which a Switch Pro Controller needs. \
Use a classic ESP32 board (ESP32-WROOM-32).";

impl Rig {
    /// A board that answers with `esp`'s script, on `COM5`, started and past its first INFO exchange.
    fn board_with(&mut self, esp: FakeSerial) -> FakeSerial {
        let esp = esp.attach(&self.clock);
        self.plug_board("COM5", &esp);
        esp
    }

    fn fresh_esp(&self) -> FakeSerial {
        FakeSerial::new(self.clock.clone())
    }

    fn esp(&self) -> Option<bridge_core::state::EspState> {
        self.state().esp
    }
}

#[test]
fn info_frame_sets_board_version_and_impl() {
    use bridge_core::board::BoardSource;
    // the C firmware 0.3.0 (the fake's default) ...
    let mut rig = Rig::new();
    let esp = rig.board("COM5");
    rig.start();
    assert!(rig.run_until(3.0, |r| r.esp().is_some_and(|e| e.info.is_some())));
    let s = rig.state();
    let e = s.esp.expect("esp");
    let info = e.info.expect("info");
    assert_eq!(
        e.firmware.as_deref(),
        Some("0.3.0"),
        "the INFO version, no boot line seen"
    );
    assert_eq!(e.protocol, Some(2));
    assert_eq!(info.implementation, Some("c"));
    assert_eq!(info.board_id, "esp32-devkit");
    assert_eq!(info.chip, "esp32");
    assert_eq!(info.chip_revision.as_deref(), Some("v3.1"));
    assert_eq!(info.bd_addr.as_deref(), Some("7C:BB:8A:13:D7:21"));
    assert_eq!(info.build_tag, None, "a C build carries no tag");
    let board = s.board.expect("board");
    assert_eq!(
        (board.id.as_str(), board.source, board.known),
        ("esp32-devkit", BoardSource::Firmware, true)
    );
    assert_eq!(board.name, "ESP32 DevKit (ESP32-WROOM-32)");
    assert!(
        rig.has_log(
            "firmware: C 0.3.0, board esp32-devkit, ESP32 v3.1, BD address 7C:BB:8A:13:D7:21"
        ),
        "{:?}",
        rig.logs()
    );
    assert_eq!(esp.info_requests(), 1, "one request, answered at once");
    assert!(!rig.has_log("legacy"), "{:?}", rig.logs());

    // ... and the Rust firmware 0.4.0 with its build tag
    let mut rig = Rig::new();
    let esp = rig.fresh_esp().rust_firmware();
    rig.board_with(esp);
    rig.start();
    assert!(rig.run_until(3.0, |r| r.esp().is_some_and(|e| e.info.is_some())));
    let e = rig.esp().unwrap();
    let info = e.info.unwrap();
    assert_eq!(e.firmware.as_deref(), Some("0.4.0"));
    assert_eq!(info.implementation, Some("rust"));
    assert_eq!(info.build_tag.as_deref(), Some("8950b84"));
    assert!(rig.has_log("firmware: Rust 0.4.0 (8950b84), board esp32-devkit"));
}

#[test]
fn an_info_of_a_board_this_app_does_not_know_is_shown_as_it_is() {
    use bridge_core::board::BoardSource;
    let mut rig = Rig::new();
    let esp = rig.fresh_esp().with_info(FakeInfo {
        board_id: "future-board".to_string(),
        ..FakeInfo::c_030()
    });
    rig.board_with(esp);
    rig.start();
    assert!(rig.run_until(3.0, |r| r.esp().is_some_and(|e| e.info.is_some())));
    let board = rig.state().board.unwrap();
    assert_eq!(
        (
            board.id.as_str(),
            board.name.as_str(),
            board.source,
            board.known
        ),
        ("future-board", "future-board", BoardSource::Firmware, false)
    );
}

#[test]
fn legacy_firmware_without_info_assumes_esp32_devkit() {
    use bridge_core::board::BoardSource;
    let mut rig = Rig::new();
    let esp = rig.fresh_esp().legacy();
    rig.board_with(esp.clone());
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::Ready));
    let ready_at = rig.clock.now();
    // nothing is decided before the third request has had its half second
    assert!(rig.state().esp.unwrap().protocol.is_none());
    assert!(rig.run_until(3.0, |r| r.esp().is_some_and(|e| e.protocol == Some(1))));
    let decided = rig.clock.now() - ready_at;
    assert!(
        (1.2..=1.7).contains(&decided),
        "legacy after 1.5 s of asking, got {decided}"
    );
    let times: Vec<f64> = esp
        .frames_of(T_COMMAND)
        .iter()
        .filter(|f| f.payload == [CMD_INFO])
        .map(|f| f.time())
        .collect();
    assert_eq!(times.len(), 3, "three requests, 0.5 s apart: {times:?}");
    assert!(near(times[1] - times[0], 0.5, 0.03) && near(times[2] - times[1], 0.5, 0.03));

    let s = rig.state();
    assert!(s.esp.as_ref().unwrap().info.is_none());
    let board = s.board.expect("a guess is made");
    assert_eq!(
        (board.id.as_str(), board.source),
        ("esp32-devkit", BoardSource::Assumed)
    );
    assert!(rig.has_log("legacy firmware (protocol 1)"));
    // the version still comes from the boot LOG, when the app sees one
    assert_eq!(s.esp.unwrap().firmware, None);
    esp.send_log("procon-bridge 0.2.0 boot, reset reason 1");
    rig.run(0.3);
    assert_eq!(rig.esp().unwrap().firmware.as_deref(), Some("0.2.0"));
    rig.run(3.0);
    assert_eq!(esp.info_requests(), 3, "it is not asked again");
}

#[test]
fn unknown_command_reply_of_legacy_firmware_is_not_shown() {
    let mut rig = Rig::new();
    let esp = rig.fresh_esp().legacy();
    rig.board_with(esp.clone());
    rig.start();
    assert!(rig.run_until(4.0, |r| r.esp().is_some_and(|e| e.protocol == Some(1))));
    assert_eq!(esp.info_requests(), 3);
    assert!(
        !rig.logs()
            .iter()
            .any(|l| l.contains("command: unknown 0x03")),
        "the app asked for it: {:?}",
        rig.logs()
    );
    // any other word of the firmware's is still the user's to read
    esp.send_log("command: unknown 0x7F");
    rig.run(0.3);
    assert!(rig.has_log("command: unknown 0x7F"));
    let events: Vec<String> = rig
        .events()
        .into_iter()
        .filter_map(|e| match e {
            BridgeEvent::Log(lines) => Some(lines),
            _ => None,
        })
        .flatten()
        .map(|l| l.text)
        .collect();
    assert!(
        !events.iter().any(|l| l.contains("unknown 0x03")),
        "nor in the events to the page: {events:?}"
    );
}

#[test]
fn a_firmware_that_answers_late_is_not_stuck_as_legacy() {
    use bridge_core::board::BoardSource;
    let mut rig = Rig::new();
    let esp = rig.fresh_esp().legacy();
    rig.board_with(esp.clone());
    rig.start();
    assert!(rig.run_until(4.0, |r| r.esp().is_some_and(|e| e.protocol == Some(1))));
    // it was only slow: an INFO arrives after the verdict
    esp.script(|s| s.info = Some(FakeInfo::rust_040()));
    esp.send_boot_info();
    assert!(rig.run_until(1.0, |r| r.esp().is_some_and(|e| e.protocol == Some(2))));
    let s = rig.state();
    assert_eq!(s.esp.unwrap().firmware.as_deref(), Some("0.4.0"));
    assert_eq!(s.board.unwrap().source, BoardSource::Firmware);
}

#[test]
fn a_boot_info_that_came_first_means_no_request_at_all() {
    let mut rig = Rig::new();
    let esp = rig.fresh_esp().boots_in(0.3);
    rig.board_with(esp.clone());
    // the firmware sends INFO at boot, before its first STATUS (the app had the port open then)
    esp.send_boot_info();
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::Ready));
    rig.run(2.0);
    assert_eq!(esp.info_requests(), 0, "{:?}", esp.frames_of(T_COMMAND));
    let e = rig.esp().unwrap();
    assert_eq!(e.firmware.as_deref(), Some("0.3.0"));
    assert_eq!(e.protocol, Some(2));
}

#[test]
fn a_first_boot_without_a_bd_address_is_asked_again_later() {
    let zero = FakeInfo {
        bd_addr: [0; 6],
        ..FakeInfo::c_030()
    };
    // by the clock: 2 s, then 4 s, then 8 s after each answer, and no more
    let mut rig = Rig::new();
    let esp = rig.fresh_esp().with_info(zero.clone()).state(1, 0);
    rig.board_with(esp.clone());
    rig.start();
    assert!(rig.run_until(3.0, |r| r.esp().is_some_and(|e| e.info.is_some())));
    assert_eq!(rig.esp().unwrap().info.unwrap().bd_addr, None);
    assert!(rig.has_log("BD address not known yet"));
    rig.run(1.0);
    assert_eq!(esp.info_requests(), 1, "not yet");
    // Bluetooth starts and the address appears
    esp.script(|s| s.info.as_mut().unwrap().bd_addr = FakeInfo::c_030().bd_addr);
    assert!(rig.run_until(3.0, |r| r
        .esp()
        .and_then(|e| e.info)
        .is_some_and(|i| i.bd_addr.is_some())));
    assert_eq!(esp.info_requests(), 2);
    rig.run(20.0);
    assert_eq!(esp.info_requests(), 2, "a known address is final");
    assert!(rig.has_log("BD address 7C:BB:8A:13:D7:21"));

    // an address that never comes: three more requests, not an endless stream
    let mut rig = Rig::new();
    let esp = rig.fresh_esp().with_info(zero).state(1, 0);
    rig.board_with(esp.clone());
    rig.start();
    rig.run(40.0);
    assert_eq!(esp.info_requests(), 1 + 3);
}

#[test]
fn a_status_past_pairing_asks_for_the_missing_bd_address_at_once() {
    let zero = FakeInfo {
        bd_addr: [0; 6],
        ..FakeInfo::c_030()
    };
    let mut rig = Rig::new();
    // status_period None: only the STATUS frames the test sends
    let esp = rig.fresh_esp().with_info(zero).state(1, 0);
    esp.script(|s| s.status_period = None);
    rig.board_with(esp.clone());
    rig.start();
    assert!(rig.run_until(3.0, |r| r.esp().is_some_and(|e| e.info.is_some())));
    assert_eq!(esp.info_requests(), 1);
    esp.script(|s| s.info.as_mut().unwrap().bd_addr = FakeInfo::c_030().bd_addr);
    esp.send_status(1, 0);
    rig.run(0.3);
    assert_eq!(esp.info_requests(), 1, "pairing is not far enough");
    esp.send_status(2, 0);
    assert!(rig.run_until(0.5, |_| esp.info_requests() == 2));
    assert!(rig.run_until(0.5, |r| r
        .esp()
        .and_then(|e| e.info)
        .is_some_and(|i| i.bd_addr.is_some())));
}

#[test]
fn version_is_known_after_flash_without_a_boot_line() {
    let runner = FakeRunner::new(false);
    let mut rig = Rig::with(
        Settings::default(),
        BridgeOptions::default(),
        Some(runner.clone()),
    );
    let esp = rig.board("COM5");
    runner.set_esp(&esp);
    rig.start();
    assert!(rig.run_until(3.0, |r| r
        .esp()
        .is_some_and(|e| e.firmware.as_deref() == Some("0.3.0"))));

    rig.cmd(Command::Flash(FlashJob::new(
        "bundled".to_string(),
        "bundled 0.4.0",
    )));
    // the new image: Rust 0.4.0. The board never prints its boot line while the app has the port closed.
    esp.script(|s| s.info = Some(FakeInfo::rust_040()));
    assert_eq!(rig.phase(), Phase::Flashing);
    assert!(rig.run_until(3.0, |r| r.phase() != Phase::Flashing));
    // after the flash the old answer is gone until the new firmware says its own
    assert!(rig.run_until(8.0, |r| r
        .esp()
        .is_some_and(|e| e.firmware.as_deref() == Some("0.4.0"))));
    let e = rig.esp().unwrap();
    assert_eq!(e.info.unwrap().implementation, Some("rust"));
    assert!(
        !rig.logs()
            .iter()
            .any(|l| l.contains("procon-bridge ") && l.contains("boot")),
        "the version came from INFO, not from a boot line: {:?}",
        rig.logs()
    );
    assert_eq!(
        esp.info_requests(),
        2,
        "one per link: before and after the flash"
    );
    assert_eq!(rig.links.open_count("COM5"), 2);
}

#[test]
fn the_board_override_wins_and_an_unknown_id_is_ignored() {
    use bridge_core::board::BoardSource;
    let mut rig = Rig::new();
    rig.board("COM5");
    rig.start();
    assert!(rig.run_until(3.0, |r| r.esp().is_some_and(|e| e.info.is_some())));
    let src = |r: &Rig| r.state().board.map(|b| (b.id, b.source));
    assert_eq!(
        src(&rig),
        Some(("esp32-devkit".to_string(), BoardSource::Firmware))
    );
    rig.cmd(Command::SelectBoard(Some("esp32-devkit".into())));
    assert_eq!(
        src(&rig),
        Some(("esp32-devkit".to_string(), BoardSource::Override))
    );
    assert_eq!(
        rig.sup.settings().devices.board.as_deref(),
        Some("esp32-devkit")
    );
    let saved = rig.events().into_iter().rev().find_map(|e| match e {
        BridgeEvent::Settings(s) => Some(s),
        _ => None,
    });
    assert_eq!(
        saved.unwrap().devices.board.as_deref(),
        Some("esp32-devkit"),
        "the shell is told"
    );
    // an id the registry does not offer is no override
    rig.cmd(Command::SelectBoard(Some("no-such-board".into())));
    assert_eq!(rig.sup.settings().devices.board, None);
    assert_eq!(src(&rig).unwrap().1, BoardSource::Firmware);
    rig.cmd(Command::SelectBoard(Some("esp32-devkit".into())));
    rig.cmd(Command::SelectBoard(None));
    assert_eq!(
        src(&rig).unwrap().1,
        BoardSource::Firmware,
        "automatic again"
    );
}

#[test]
fn a_saved_override_is_the_board_before_anything_ran() {
    use bridge_core::board::BoardSource;
    let mut settings = Settings::default();
    settings.devices.board = Some("esp32-devkit".into());
    let rig = Rig::with(settings, BridgeOptions::default(), None);
    let board = rig.state().board.expect("board");
    assert_eq!(
        (board.id.as_str(), board.source),
        ("esp32-devkit", BoardSource::Override)
    );
    // without one, a stopped bridge with no port listed knows nothing
    assert_eq!(Rig::new().state().board, None);
}

#[test]
fn a_blank_board_is_the_only_board_that_uses_its_usb_chip_until_the_chip_is_read() {
    use bridge_core::board::{BoardSource, DetectStatus};
    let runner = FakeRunner::new(false);
    runner.answer_detect(Ok(esp32_facts()));
    let mut rig = Rig::with(
        Settings::default(),
        BridgeOptions::default(),
        Some(runner.clone()),
    );
    // a board with no bridge firmware: it never says a byte
    let esp = rig.fresh_esp().silent();
    rig.board_with(esp.clone());
    runner.set_esp(&esp);
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::LinkOpen));
    let board = rig.state().board.expect("a guess from the CP210x");
    assert_eq!(
        (board.id.as_str(), board.source),
        ("esp32-devkit", BoardSource::Assumed)
    );
    assert_eq!(rig.state().detect.status, DetectStatus::Idle);

    rig.cmd(Command::DetectBoard);
    assert_eq!(rig.phase(), Phase::Detecting);
    assert_eq!(rig.state().detect.status, DetectStatus::Running);
    assert!(rig.state().esp.is_none(), "the port is released");
    assert!(
        rig.run_until(2.0, |r| r.state().detect.status == DetectStatus::Found),
        "{:?}",
        rig.state().detect
    );
    let calls = runner.detects.lock().unwrap().clone();
    assert_eq!(
        calls,
        [("COM5".to_string(), true)],
        "read with the port closed"
    );
    let s = rig.state();
    let board = s.board.expect("board");
    assert_eq!(
        (board.id.as_str(), board.source),
        ("esp32-devkit", BoardSource::Detected),
        "measured, no longer a guess"
    );
    let facts = s.detect.facts.expect("facts");
    assert_eq!(facts.summary, "ESP32 v3.1, 4MB, 2 cores");
    assert_eq!(facts.mac.as_deref(), Some("7c:bb:8a:13:d7:20"));
    assert_eq!(s.detect.candidates.len(), 1);
    assert!(rig.has_log("detect board: ESP32 v3.1, 4MB, 2 cores on COM5"));
    assert!(rig.has_log("detect board: fits esp32-devkit"));
    // the board restarted: the bridge opens the port again by itself
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::LinkOpen));
    assert_eq!(rig.links.open_count("COM5"), 2);
    assert_eq!(
        rig.state().board.unwrap().source,
        BoardSource::Detected,
        "the reading holds across the reopen"
    );
}

#[test]
fn detect_reports_unsupported_chip_message() {
    use bridge_core::board::DetectStatus;
    let runner = FakeRunner::new(false);
    runner.answer_detect(Ok(s3_facts()));
    let mut rig = Rig::with(
        Settings::default(),
        BridgeOptions::default(),
        Some(runner.clone()),
    );
    let esp = rig.fresh_esp().silent();
    rig.board_with(esp.clone());
    runner.set_esp(&esp);
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::LinkOpen));
    assert!(rig.state().board.is_some(), "the USB chip made a guess");

    rig.cmd(Command::DetectBoard);
    assert!(rig.run_until(2.0, |r| r.state().detect.status
        == DetectStatus::Unsupported));
    let s = rig.state();
    assert_eq!(s.detect.message.as_deref(), Some(S3_MESSAGE));
    assert_eq!(
        s.detect.facts.unwrap().summary,
        "ESP32-S3 v3.1, 4MB, 2 cores"
    );
    assert!(s.detect.candidates.is_empty());
    assert_eq!(
        s.board, None,
        "the chip was read: no board, and no guess from the USB chip"
    );
    assert!(rig.has_log(&format!("detect board: {S3_MESSAGE}")));

    // the single-core ESP32 and the eFuse case have their own sentences
    runner.answer_detect(Ok(facts("esp32", &["WiFi", "BT", "Single Core", "160MHz"])));
    rig.cmd(Command::DetectBoard);
    assert!(rig.run_until(2.0, |r| r.state().detect.status
        == DetectStatus::Unsupported
        && r.state()
            .detect
            .message
            .as_deref()
            .is_some_and(|m| m.contains("single-core"))));
}

#[test]
fn a_firmware_that_names_its_board_beats_a_detection_that_refused_the_chip() {
    use bridge_core::board::{BoardSource, DetectStatus};
    let runner = FakeRunner::new(false);
    runner.answer_detect(Ok(s3_facts()));
    let mut rig = Rig::with(
        Settings::default(),
        BridgeOptions::default(),
        Some(runner.clone()),
    );
    let esp = rig.board("COM5");
    runner.set_esp(&esp);
    rig.start();
    assert!(rig.run_until(3.0, |r| r.esp().is_some_and(|e| e.info.is_some())));
    rig.cmd(Command::DetectBoard);
    assert!(rig.run_until(2.0, |r| r.state().detect.status
        == DetectStatus::Unsupported));
    // the board restarts into its firmware; its INFO is the truth
    assert!(rig.run_until(8.0, |r| r.esp().is_some_and(|e| e.info.is_some())));
    assert_eq!(rig.state().board.unwrap().source, BoardSource::Firmware);
}

#[test]
fn detect_fails_with_a_sentence_when_the_chip_cannot_be_read_or_no_runner_exists() {
    use bridge_core::board::DetectStatus;
    let runner = FakeRunner::new(false);
    runner.answer_detect(Err(
        "Failed to connect to the ESP32 ROM bootloader. Hold BOOT, tap EN, release BOOT, then Retry."
            .to_string(),
    ));
    let mut rig = Rig::with(
        Settings::default(),
        BridgeOptions::default(),
        Some(runner.clone()),
    );
    let esp = rig.board("COM5");
    runner.set_esp(&esp);
    rig.start();
    assert!(rig.run_until(3.0, |r| r.phase() == Phase::Ready));
    rig.cmd(Command::DetectBoard);
    assert!(rig.run_until(2.0, |r| r.state().detect.status == DetectStatus::Failed));
    let d = rig.state().detect;
    assert!(d.message.unwrap().contains("Hold BOOT"));
    assert!(d.facts.is_none());
    assert!(rig.has_log("detect board failed:"));
    assert!(
        rig.run_until(8.0, |r| r.phase() == Phase::Ready),
        "the bridge recovers by itself"
    );

    // a build without a flasher
    let mut rig = Rig::new();
    rig.board("COM5");
    rig.cmd(Command::DetectBoard);
    let d = rig.state().detect;
    assert_eq!(d.status, DetectStatus::Failed);
    assert!(d.message.unwrap().contains("cannot read the chip"));
}

#[test]
fn detecting_works_while_the_bridge_is_stopped_and_stop_and_flash_wait_for_it() {
    use bridge_core::board::DetectStatus;
    let runner = FakeRunner::new(false);
    runner.answer_detect(Ok(esp32_facts()));
    let mut rig = Rig::with(
        Settings::default(),
        BridgeOptions::default(),
        Some(runner.clone()),
    );
    let esp = rig.board("COM5");
    runner.set_esp(&esp);
    rig.cmd(Command::DetectBoard);
    assert_eq!(rig.phase(), Phase::Detecting);
    // nothing else may use the port meanwhile
    rig.cmd(Command::Flash(FlashJob::new("x".to_string(), "x")));
    let last = rig.events().into_iter().rev().find_map(|e| match e {
        BridgeEvent::Flash(p) => Some(p),
        _ => None,
    });
    assert_eq!(last.unwrap().stage, FlashStage::Error);
    assert!(runner.calls.lock().unwrap().is_empty());
    rig.cmd(Command::Start);
    assert!(!rig.state().running, "Start waits for the reading");
    assert!(rig.run_until(2.0, |r| r.state().detect.status == DetectStatus::Found));
    assert_eq!(rig.phase(), Phase::Stopped);
    assert_eq!(
        rig.links.open_count("COM5"),
        0,
        "the bridge never opened the port"
    );
    // another port: what was read on COM5 says nothing about it
    let other = rig.fresh_esp();
    rig.ports.plug(FakePorts::cp210x("COM7"));
    rig.links.attach("COM7", &other);
    rig.cmd(Command::SelectPort(Some("COM7".into())));
    assert_eq!(rig.state().detect.status, DetectStatus::Idle);
}

// -------------------------------------------------------------- no serial

#[test]
fn no_serial_streams_without_a_port_and_never_touches_one() {
    let opts = BridgeOptions {
        no_serial: true,
        ..BridgeOptions::default()
    };
    let mut rig = Rig::with(Settings::default(), opts, None);
    rig.pad("pad1", 0.0);
    rig.start();
    assert!(rig.run_until(5.0, |r| r.phase() == Phase::Streaming));
    rig.run(1.0);
    let s = rig.state();
    assert!(s.esp.is_none() && s.link_problem.is_none());
    assert!(rig.state().controller.is_some());
    assert!(
        rig.sup.latency_stats().total.proc.len() > 100,
        "PC timing is measured"
    );
    assert!(rig.has_log("--no-serial"));
}

// ------------------------------------------------------ the threaded Bridge

#[test]
fn the_bridge_handle_runs_the_supervisor_on_its_own_thread() {
    let clock: Arc<dyn Clock> = Arc::new(MonotonicClock::new());
    let esp = FakeSerial::new(clock.clone());
    esp.script(|s| s.status_period = Some(0.2));
    let ports = FakePorts::new();
    ports.plug(FakePorts::cp210x("COM5"));
    let links = FakeLinks::new();
    links.attach("COM5", &esp);
    let events: Arc<Mutex<Vec<BridgeEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_events = Arc::clone(&events);
    let (c2, p2, l2) = (Arc::clone(&clock), ports.clone(), links.clone());
    let bridge = Bridge::spawn_with(
        Settings::default(),
        Arc::new(move |e| sink_events.lock().unwrap().push(e)),
        None,
        BridgeOptions::default(),
        move || BridgeDeps {
            clock: Arc::clone(&c2),
            hid: Box::new(SharedHid::new()),
            ports: Box::new(p2),
            links: Box::new(l2),
            host: Box::new(ThreadHost::new(Arc::clone(&c2), PriorityPref::Normal)),
        },
    );
    assert_eq!(bridge.state().phase, Phase::Stopped);
    bridge.send(Command::Start);
    let t = std::time::Instant::now();
    while bridge.state().phase != Phase::Ready {
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", bridge.state());
        // the fake ESP32 sends its STATUS from `tick`: this thread is its clock
        esp.tick();
        std::thread::sleep(Duration::from_millis(20));
    }
    let s = bridge.state();
    assert!(s.running);
    assert_eq!(s.esp.unwrap().port, "COM5");
    assert!(
        s.priority.is_some(),
        "the input thread reported its scheduling"
    );
    let log = bridge.log_snapshot();
    assert!(log.iter().any(|l| l.text == "bridge: start"));
    let devices = bridge.list_devices();
    assert_eq!(devices.ports.len(), 1);
    let summary = bridge.latency_summary();
    assert!(
        summary[0].starts_with("--- latency summary,"),
        "{summary:?}"
    );
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, BridgeEvent::State(s) if s.phase == Phase::Ready)),
        "the state event was emitted"
    );
    bridge.send(Command::Stop);
    let t = std::time::Instant::now();
    while bridge.state().phase != Phase::Stopped {
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(esp.closed_by_pc(), "the port is released on stop");
    bridge.shutdown();
}

#[test]
fn dropping_the_bridge_handle_stops_the_threads_and_releases_the_port() {
    let clock: Arc<dyn Clock> = Arc::new(MonotonicClock::new());
    let esp = FakeSerial::new(clock.clone());
    let ports = FakePorts::new();
    ports.plug(FakePorts::cp210x("COM5"));
    let links = FakeLinks::new();
    links.attach("COM5", &esp);
    let (c2, p2, l2) = (Arc::clone(&clock), ports.clone(), links.clone());
    let bridge = Bridge::spawn_with(
        Settings::default(),
        Arc::new(|_| {}),
        None,
        BridgeOptions::default(),
        move || BridgeDeps {
            clock: Arc::clone(&c2),
            hid: Box::new(SharedHid::new()),
            ports: Box::new(p2),
            links: Box::new(l2),
            host: Box::new(ThreadHost::new(Arc::clone(&c2), PriorityPref::Normal)),
        },
    );
    bridge.send(Command::Start);
    let t = std::time::Instant::now();
    while links.open_count("COM5") == 0 {
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(bridge);
    assert!(esp.closed_by_pc());
}

// A `PortEntry` is plain data: keep the import honest.

#[test]
fn the_real_bridge_spawns_lists_devices_and_shuts_down_without_opening_anything() {
    // The system devices: hidapi and the OS port list. Listing reads the registry; no COM port is opened
    // because the bridge is never started.
    let bridge = Bridge::spawn(Settings::default(), Arc::new(|_| {}), None);
    assert_eq!(bridge.state().phase, Phase::Stopped);
    let devices = bridge.list_devices();
    assert!(devices.ports.iter().all(|p| !p.name.is_empty()));
    assert_eq!(
        bridge.state().phase,
        Phase::Stopped,
        "listing does not start anything"
    );
    assert!(bridge.log_snapshot().is_empty());
    bridge.shutdown();
}
