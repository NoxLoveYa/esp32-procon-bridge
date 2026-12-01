//! The input loop against fakes: `FakeHid` + `VirtualClock` + a capturing writer. Ports the pump, Omega
//! and rumble tests of the Python bridge's tests, plus the tests of what the Rust design adds (control
//! ring, hand-off ring, live state, event ring, thread).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bridge_core::hid::{open_pad, setup_pad, Bus, HidEntry, PadOpenOptions, SetupInput};
use bridge_core::io::{
    Clock, FrameWriter, Handoff, HidPort, InputCtl, LinkLost, LinkShared, PadLost, PadSetup,
};
use bridge_core::parse::{DS_RUMBLE_LEN, DS_TS_UNIT};
use bridge_core::pump::{spawn_input, Flow, Pump, KEEPALIVE_MS};
use bridge_core::sys::PriorityPref;
use bridge_core::telemetry::{input_channel, InputShared, PumpEvent, SupervisorEnds};
use bridge_core::testkit::fake_hid::{FakeHid, FakeHidBackend};
use bridge_core::testkit::{DsReport, VirtualClock};
use bridge_core::{ConvSettings, Format, Layout};
use procon_protocol::{encode_command, FrameDecoder, CMD_PAIR, T_INPUT, T_PING};

type Sent = Arc<Mutex<Vec<(f64, Vec<u8>)>>>;

/// Records every write with its virtual time; can stop the pump after n writes or fail on demand.
struct CaptureLink {
    clock: Arc<VirtualClock>,
    sent: Sent,
    stop_after: Option<(usize, Arc<InputShared>)>,
    fail: Arc<AtomicBool>,
}

impl FrameWriter for CaptureLink {
    fn write(&mut self, bytes: &[u8]) -> Result<(), LinkLost> {
        if self.fail.load(Ordering::Relaxed) {
            return Err(LinkLost("serial write failed: gone".to_string()));
        }
        let mut sent = self.sent.lock().unwrap();
        sent.push((self.clock.now(), bytes.to_vec()));
        if let Some((n, shared)) = &self.stop_after {
            if sent.len() == *n {
                shared.request_stop();
            }
        }
        Ok(())
    }
}

struct Rig {
    clock: Arc<VirtualClock>,
    pump: Pump,
    sup: SupervisorEnds,
    sent: Sent,
    link_shared: Arc<LinkShared>,
    link_fail: Arc<AtomicBool>,
}

fn ok<T, E>(r: Result<T, E>) {
    assert!(r.is_ok(), "ring was full");
}

impl Rig {
    fn new() -> Rig {
        let clock = Arc::new(VirtualClock::new());
        let (ends, sup) = input_channel();
        let c: Arc<dyn Clock> = clock.clone();
        Rig {
            link_shared: Arc::new(LinkShared::new(clock.now())),
            clock,
            pump: Pump::new(c, ends),
            sup,
            sent: Arc::default(),
            link_fail: Arc::default(),
        }
    }

    fn start(&self) -> f64 {
        self.clock.now()
    }

    fn pad(&mut self, dev: &FakeHid, setup: PadSetup) {
        ok(self
            .sup
            .hand_off(Handoff::Pad(Box::new(dev.clone()), setup)));
    }

    fn link(&mut self) {
        self.link_with(None);
    }

    fn link_with(&mut self, stop_after: Option<usize>) {
        let writer = CaptureLink {
            clock: Arc::clone(&self.clock),
            sent: Arc::clone(&self.sent),
            stop_after: stop_after.map(|n| (n, Arc::clone(self.sup.shared()))),
            fail: Arc::clone(&self.link_fail),
        };
        ok(self.sup.hand_off(Handoff::Link(
            Box::new(writer),
            Arc::clone(&self.link_shared),
        )));
    }

    fn ctl(&mut self, c: InputCtl) {
        ok(self.sup.send(c));
    }

    /// Step until the pump goes idle (pad gone) or stops.
    fn run(&mut self) -> Flow {
        for _ in 0..400_000 {
            match self.pump.step() {
                Flow::Continue => {}
                other => return other,
            }
        }
        panic!("the pump never went idle");
    }

    fn events(&mut self) -> Vec<PumpEvent> {
        let mut v = Vec::new();
        self.sup.drain_events(|e| v.push(e));
        v
    }

    /// (time, payload) of every INPUT frame written, in order. A write with a PING in front counts once.
    fn inputs(&self) -> Vec<(f64, Vec<u8>)> {
        let mut out = Vec::new();
        for (t, bytes) in self.sent.lock().unwrap().iter() {
            for (ty, payload) in frames(bytes) {
                if ty == T_INPUT {
                    out.push((*t, payload));
                }
            }
        }
        out
    }

    /// Times of the writes that carried a PING.
    fn ping_times(&self) -> Vec<f64> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, b)| frames(b).iter().any(|(ty, _)| *ty == T_PING))
            .map(|(t, _)| *t)
            .collect()
    }
}

fn frames(bytes: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut out = Vec::new();
    FrameDecoder::new().feed(bytes, 0.0, |ty, p| out.push((ty, p.to_vec())));
    out
}

fn setup_for(
    clock: &Arc<VirtualClock>,
    dev: &FakeHid,
    format: Format,
    bus: Option<bool>,
) -> PadSetup {
    let mut port = dev.clone();
    let input = SetupInput {
        format: Some(format),
        bus_bluetooth: bus,
        vid: 0x054C,
        pid: 0x0CE6,
        has_motors: true,
        conv: ConvSettings::default(),
    };
    setup_pad(&mut port, clock.as_ref(), &input)
        .expect("setup")
        .0
}

fn dualsense_usb(clock: &Arc<VirtualClock>, dev: &FakeHid) -> PadSetup {
    setup_for(clock, dev, Format::DualSense, Some(false))
}

/// `(ax, ay, az, gx, gy, gz)` of the 3 IMU samples of an INPUT payload.
fn imu_of(payload: &[u8]) -> Vec<[i16; 6]> {
    (0..3)
        .map(|s| {
            std::array::from_fn(|k| {
                let at = 9 + 12 * s + 2 * k;
                i16::from_le_bytes([payload[at], payload[at + 1]])
            })
        })
        .collect()
}

fn moving_pad_report(i: usize, last: Option<usize>) -> Vec<u8> {
    let i = last.map_or(i, |l| i.min(l));
    DsReport {
        gyro: [0, 1500 + 10 * i as i16, 0],
        accel: [0, 8192, 0],
        ts: (i as f64 * 0.004 / DS_TS_UNIT).round_ties_even() as u32,
        ..Default::default()
    }
    .build()
}

fn times(start: f64, n: usize, step: f64) -> Vec<f64> {
    (0..n).map(|i| start + step * i as f64).collect()
}

fn approx(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

// ------------------------------------------------------------------ pad reads

#[test]
fn pump_never_polls_with_timeout_0_and_leaves_the_device_blocking() {
    // hid_read_timeout (read(n, ms > 0)) wakes as soon as a report arrives, so no non-blocking mode is
    // needed; read(n, 0) on a blocking device would stall the loop.
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 60, 0.004)).end(start + 0.2);
    let setup = dualsense_usb(&rig.clock, &dev);
    assert!(dev.is_blocking() && dev.read_timeouts().is_empty()); // known pad and bus: nothing is peeked
    rig.pad(&dev, setup);
    rig.link();
    rig.run();
    let timeouts = dev.read_timeouts();
    assert!(!timeouts.is_empty() && timeouts.iter().all(|t| *t == KEEPALIVE_MS));
    assert!(dev.is_blocking());
}

#[test]
fn pump_sends_one_input_per_report_at_250hz_without_delay() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 400, 0.004)).end(start + 1.6);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    assert_eq!(rig.run(), Flow::Idle);
    let frames = rig.inputs();
    let keepalives = rig.sup.shared().counters().keepalives as usize;
    assert_eq!(frames.len(), 400 + keepalives); // one per report, no cap, no batching
    assert!(keepalives <= 1); // (the one at the very end: the pad went quiet)
                              // each INPUT leaves at the instant its report arrives (virtual time: zero processing)
    for (i, (t, _)) in frames[..400].iter().enumerate() {
        assert!(
            approx(*t, start + 0.004 * i as f64, 1e-9),
            "frame {i} at {t}"
        );
    }
    assert_eq!(rig.sup.shared().counters().reports, 400);
}

#[test]
fn pump_sends_every_queued_report_and_resends_when_quiet() {
    let mut rig = Rig::new();
    let start = rig.start();
    // One report, a quiet 30 ms, then 39 reports queued at once (a stall of the host), then the pad
    // goes quiet again. Reports queued while the pump runs all go out; only the backlog from before a
    // pad's first read is dropped (`a_backlog_from_before_the_first_read_sends_only_the_newest_report`).
    let times: Vec<f64> = std::iter::once(start)
        .chain(std::iter::repeat_n(start + 0.03, 39))
        .collect();
    let dev = FakeHid::new(&rig.clock, times)
        .make(|_| {
            DsReport {
                b0: 0x08 | 0x20,
                accel: [0, 8192, 0],
                ..Default::default()
            }
            .build()
        })
        .end(start + 0.1);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.link_shared.set_motors(200, 40);
    rig.run();
    let sent = rig.sent.lock().unwrap().clone();
    assert!(!sent.is_empty(), "nothing was sent");
    for (_, bytes) in &sent {
        let f = frames(bytes);
        assert!(f.len() == 1 && f[0].0 == T_INPUT && f[0].1.len() == 45);
    }
    // Cross held -> B; resting flat -> accel (-688, 0, 4038) in the first IMU sample
    let first = frames(&sent[0].1).remove(0).1;
    assert_eq!(first[0], 0x04);
    assert_eq!(&imu_of(&first)[0][..3], &[-688, 0, 4038]);
    // the first report at once; the pad is quiet for 30 ms: the state is re-sent every 8 ms
    let t: Vec<f64> = sent.iter().map(|(t, _)| *t).collect();
    assert_eq!(t[0], start);
    for (i, x) in t[1..4].iter().enumerate() {
        assert!(approx(*x, start + 0.008 * (i + 1) as f64, 1e-9), "{t:?}");
    }
    // then one INPUT per queued report, all at the same instant
    let burst = t.iter().filter(|x| approx(**x, start + 0.03, 1e-9)).count();
    assert_eq!(burst, 39, "{t:?}");
    assert_eq!(rig.sup.shared().counters().reports, 40);
    assert_eq!(rig.sup.shared().counters().stale_dropped, 0);
    // idle again until the pad goes away: re-sent every 8 ms
    let resends = &t[4 + 39..];
    assert!(
        (8..=10).contains(&resends.len()),
        "{} resends",
        resends.len()
    );
    for pair in resends.windows(2) {
        assert!(approx(
            pair[1] - pair[0],
            f64::from(KEEPALIVE_MS) / 1000.0,
            1e-9
        ));
    }
    let writes = dev.rumble_writes();
    assert!(writes.contains(&(200, 40)));
    assert_eq!(writes.last(), Some(&(0, 0)));
}

#[test]
fn a_backlog_from_before_the_first_read_sends_only_the_newest_report() {
    // Windows queues the reports a pad sends while it is being opened (about 60, measured); without
    // the drain they went out as one burst of stale input. Only the newest is worth sending.
    let mut rig = Rig::new();
    let start = rig.start();
    let mut reports_at = vec![start - 0.1; 60]; // all due already
    reports_at.extend(times(start + 0.05, 10, 0.004)); // then a live pad, every 4 ms
    let dev = FakeHid::new(&rig.clock, reports_at)
        .make(|i| {
            DsReport {
                lx: if i < 60 { 100 + i as u8 } else { 200 },
                accel: [0, 8192, 0],
                ..Default::default()
            }
            .build()
        })
        .end(start + 0.5);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    // one step: attach, the first read, the drain, one INPUT
    assert_eq!(rig.pump.step(), Flow::Continue);
    let c = rig.sup.shared().counters();
    assert_eq!((c.reports, c.stale_dropped), (1, 59));
    assert_eq!(dev.reports_read(), 60);
    assert_eq!(
        rig.sup.live().pad.lx,
        159,
        "the newest of the backlog is the one that was sent"
    );
    assert_eq!(rig.inputs().len(), 1, "no burst");
    assert_eq!(
        rig.inputs()[0].0,
        start,
        "sent at once, the drain moved no time"
    );
    // from then on every report is sent
    rig.run();
    let c = rig.sup.shared().counters();
    assert_eq!(c.reports, 11);
    assert_eq!(c.stale_dropped, 59);
    // read_queued never waits: the only timed reads are the pump's own 8 ms ones
    assert!(dev.read_timeouts().iter().all(|t| *t == KEEPALIVE_MS));
}

#[test]
fn a_pad_with_nothing_queued_loses_nothing_and_a_second_pad_gets_its_own_drain() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 20, 0.004)).end(start + 0.2);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.run();
    assert_eq!(rig.sup.shared().counters().stale_dropped, 0);
    assert_eq!(rig.sup.shared().counters().reports, 20);

    // another pad is attached later, with its own backlog
    let now = rig.clock.now();
    let backlog = FakeHid::new(&rig.clock, vec![now; 8]).end(now + 0.05);
    let setup = dualsense_usb(&rig.clock, &backlog);
    rig.pad(&backlog, setup);
    rig.run();
    assert_eq!(rig.sup.shared().counters().stale_dropped, 7);
    assert_eq!(rig.sup.shared().counters().reports, 21);
}

#[test]
fn pump_records_a_sample_per_report_and_pings_every_100ms_when_asked() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 300, 0.004)).end(start + 1.3);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.ctl(InputCtl::Ping(true));
    rig.run();
    let mut samples = Vec::new();
    rig.sup.drain_samples(|s| samples.push(s));
    assert_eq!(samples.len(), 300);
    let intervals: Vec<f64> = samples.iter().filter_map(|s| s.interval_opt()).collect();
    assert_eq!(intervals.len(), 299); // the first report has no interval
    assert!(intervals.iter().all(|i| approx(*i, 0.004, 1e-9)));
    let pings = rig.ping_times();
    assert!(
        pings.len() == 12 || pings.len() == 13,
        "{} pings",
        pings.len()
    );
    for w in pings.windows(2).take(3) {
        assert!(approx(w[1] - w[0], 0.1, 0.005));
    }
    // PROTOCOL.md: in a combined write the PING goes first, then the INPUT, 59 bytes in all
    let first_ping = rig
        .sent
        .lock()
        .unwrap()
        .iter()
        .find(|(_, b)| b.len() == 59)
        .cloned()
        .expect("a PING+INPUT write");
    let f = frames(&first_ping.1);
    assert_eq!(
        f.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
        vec![T_PING, T_INPUT]
    );
    // tokens start at 1 and count up; every one was recorded for the RX side
    let tokens: Vec<u32> = rig
        .sent
        .lock()
        .unwrap()
        .iter()
        .flat_map(|(_, b)| frames(b))
        .filter(|(t, _)| *t == T_PING)
        .map(|(_, p)| u32::from_le_bytes([p[0], p[1], p[2], p[3]]))
        .collect();
    assert_eq!(tokens, (1..=tokens.len() as u32).collect::<Vec<_>>());
    assert!(rig.link_shared.pings.take(1).is_some());
}

#[test]
fn pump_does_not_ping_unless_asked_but_still_records_samples() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 50, 0.004)).end(start + 0.3);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.run();
    assert!(rig.ping_times().is_empty());
    assert_eq!(rig.sup.drain_samples(|_| {}), 50);
    assert_eq!(rig.link_shared.pings.pending(), 0);
}

#[test]
fn pump_zeroes_the_gyro_but_keeps_the_accel_when_the_pad_goes_quiet() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 50, 0.004))
        .make(|i| moving_pad_report(i, None))
        .end(start + 0.5);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.run();
    let last_report = start + 0.004 * 49.0;
    let frames = rig.inputs();
    let live = imu_of(
        &frames
            .iter()
            .find(|(t, _)| approx(*t, last_report, 1e-9))
            .unwrap()
            .1,
    );
    assert!(live[2][3..].iter().any(|g| *g != 0)); // the pad was turning
    let early = imu_of(
        &frames
            .iter()
            .find(|(t, _)| *t > last_report + 0.01)
            .unwrap()
            .1,
    );
    assert!(early[2][3..].iter().any(|g| *g != 0)); // 10 ms: still holding
    let late: Vec<_> = frames
        .iter()
        .filter(|(t, _)| *t > last_report + 0.025)
        .collect();
    assert!(!late.is_empty());
    for (_, p) in late {
        for s in imu_of(p) {
            assert_eq!(s[3..], [0, 0, 0]); // gyro 0 in all 3 samples
            assert_eq!(s[..3], live[2][..3]); // accel held
        }
    }
}

#[test]
fn pump_treats_byte_identical_repeats_of_a_dead_pad_as_a_stall() {
    // The Omega receiver keeps sending its last report, byte for byte, when the pad is off.
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 150, 0.004))
        .make(|i| moving_pad_report(i, Some(49)))
        .end(start + 0.7);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.run();
    let last_fresh = start + 0.004 * 49.0;
    let frames = rig.inputs();
    assert!(frames.len() >= 150); // still one INPUT per report
    let during: Vec<_> = frames
        .iter()
        .filter(|(t, _)| *t > last_fresh + 1e-9 && *t <= last_fresh + 0.016)
        .collect();
    assert!(!during.is_empty());
    assert!(during.iter().all(|(_, p)| imu_of(p)[2][3..] != [0, 0, 0])); // under 20 ms: not yet
    let after: Vec<_> = frames
        .iter()
        .filter(|(t, _)| *t > last_fresh + 0.025)
        .collect();
    assert!(after.len() > 60);
    for (_, p) in after {
        for s in imu_of(p) {
            assert_eq!(s[3..], [0, 0, 0]);
            assert!(s[0] != 0 || s[1] != 0);
        }
    }
}

#[test]
fn pump_stops_when_asked() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 400, 0.004)).end(start + 5.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link_with(Some(10)); // the writer asks for a stop on its 10th write
    assert_eq!(rig.run(), Flow::Stop); // returns Stop, no PadLost
    assert_eq!(rig.sent.lock().unwrap().len(), 10);
    assert!(!rig.pump.has_pad() && !rig.pump.has_link());
    assert!(rig.events().is_empty());
}

#[test]
fn a_stop_message_in_the_control_ring_stops_the_pump_too() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 400, 0.004)).end(start + 5.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    for _ in 0..5 {
        rig.pump.step();
    }
    rig.ctl(InputCtl::Stop);
    assert_eq!(rig.pump.step(), Flow::Stop);
    assert_eq!(rig.sent.lock().unwrap().len(), 5);
}

#[test]
fn pump_drops_the_link_and_reports_link_lost_when_serial_dies() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, vec![start; 30]).end(start + 5.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.link_shared.set_error(); // the RX thread saw the port vanish
    rig.pump.step();
    assert!(!rig.pump.has_link() && rig.pump.has_pad());
    assert!(rig.sent.lock().unwrap().is_empty());
    let events = rig.events();
    assert!(
        matches!(events.as_slice(), [PumpEvent::LinkLost(m)] if m.contains("serial")),
        "{events:?}"
    );
    assert!(!rig.sup.shared().link_present());
}

#[test]
fn a_failed_write_drops_the_link_but_the_pad_keeps_flowing_to_the_live_view() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 20, 0.004)).end(start + 1.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    for _ in 0..5 {
        rig.pump.step();
    }
    rig.link_fail.store(true, Ordering::Relaxed);
    rig.pump.step();
    assert!(!rig.pump.has_link());
    let events = rig.events();
    assert!(matches!(events.as_slice(), [PumpEvent::LinkLost(m)] if m.contains("write failed")));
    rig.run();
    assert_eq!(rig.sent.lock().unwrap().len(), 5);
    assert_eq!(rig.sup.shared().counters().reports, 20);
}

// ----------------------------------------------------------- no link, no pad

#[test]
fn with_a_pad_and_no_link_the_live_state_still_flows_and_nothing_is_written() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 40, 0.004))
        .make(|i| {
            DsReport {
                lx: 255,
                b0: 0x28,
                accel: [0, 8192, 0],
                ts: (i as f64 * 0.004 / DS_TS_UNIT).round_ties_even() as u32,
                ..Default::default()
            }
            .build()
        })
        .end(start + 0.2);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    for _ in 0..40 {
        rig.pump.step();
    }
    assert!(rig.sent.lock().unwrap().is_empty());
    let live = rig.sup.live().clone();
    assert_eq!(live.reports, 40);
    assert_eq!(live.pad.lx, 255);
    assert!(live.pad.cross);
    assert_eq!(live.head[0], 0x04); // Cross -> B on the Switch
    assert_eq!(live.raw_bytes()[0], 0x01);
    assert_eq!(live.raw_bytes().len(), 64);
    assert!(!live.stalled);
    assert_eq!(rig.sup.drain_samples(|_| {}), 40);
    assert!(rig.sup.shared().pad_present() && !rig.sup.shared().link_present());
}

/// The live state carries the touchpad's operating point in joystick mode (reports and keep-alives
/// alike) and nothing in default mode.
#[test]
fn the_live_state_carries_the_touch_operating_point_in_joystick_mode_only() {
    use bridge_core::parse::TouchPoint;
    use bridge_core::touch::{Curve, TouchCfg, TouchMode};
    let run = |mode: TouchMode| {
        let mut rig = Rig::new();
        let start = rig.start();
        // a finger moving right at 0.5 pad widths per second: 960 units/s = 3.84 units per 4 ms
        let dev = FakeHid::new(&rig.clock, times(start, 60, 0.004))
            .make(|i| {
                DsReport {
                    touch: [
                        TouchPoint {
                            active: true,
                            id: 1,
                            x: 400 + (i as f64 * 3.84) as u16,
                            y: 500,
                        },
                        TouchPoint::default(),
                    ],
                    ts: (i as f64 * 0.004 / DS_TS_UNIT).round_ties_even() as u32,
                    accel: [0, 8192, 0],
                    ..Default::default()
                }
                .build()
            })
            .end(start + 0.5);
        let mut port = dev.clone();
        let input = SetupInput {
            format: Some(Format::DualSense),
            bus_bluetooth: Some(false),
            vid: 0x054C,
            pid: 0x0CE6,
            has_motors: true,
            conv: ConvSettings {
                touch: TouchCfg {
                    mode,
                    smoothing_ms: 0,
                    deadzone: 0.0,
                    curve: Curve::Linear,
                    ..TouchCfg::default()
                },
                ..ConvSettings::default()
            },
        };
        let setup = setup_pad(&mut port, rig.clock.as_ref(), &input)
            .expect("setup")
            .0;
        rig.pad(&dev, setup);
        for _ in 0..60 {
            rig.pump.step();
        }
        let after_reports = rig.sup.live().clone();
        // the pad goes quiet: the keep-alive path publishes the stale guard (the output reads 0)
        for _ in 0..16 {
            // 8 ms each: 128 ms without a report, past the 100 ms of the guard
            rig.pump.step();
        }
        (after_reports, rig.sup.live().clone())
    };
    let (reports, quiet) = run(TouchMode::Joystick);
    let t = reports
        .touch
        .expect("joystick mode publishes the touch values");
    assert!(
        // whole pad units: the finger steps 3 or 4 per report, so the speed wobbles around 0.5
        (t.speed - 0.5).abs() < 0.05 && (t.m - 0.333).abs() < 0.05,
        "{t:?}"
    );
    assert!(t.out[0] > 0.3 && t.out[1].abs() < 1e-6, "{t:?}");
    assert!(reports.pad.touch[0].active && reports.pad.touch_valid);
    let q = quiet.touch.expect("still joystick mode");
    assert_eq!(
        q.out,
        [0.0, 0.0],
        "the keep-alive path applies the stale guard: {q:?}"
    );
    let (reports, quiet) = run(TouchMode::Default);
    assert!(reports.touch.is_none() && quiet.touch.is_none());
    assert!(
        reports.pad.touch[0].active,
        "the raw touch points are published either way"
    );
}

#[test]
fn with_a_link_and_no_pad_the_pump_idles_and_only_writes_control_frames() {
    let mut rig = Rig::new();
    rig.link();
    assert_eq!(rig.pump.step(), Flow::Idle);
    let pair = encode_command(CMD_PAIR);
    rig.ctl(InputCtl::frame(&pair).unwrap());
    assert_eq!(rig.pump.step(), Flow::Idle);
    let sent = rig.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, pair.to_vec()); // written as it is
    assert_eq!(rig.sup.shared().counters().ctl_frames, 1);
    // without a link a control frame is dropped, not queued for later
    let mut rig = Rig::new();
    rig.ctl(InputCtl::frame(&pair).unwrap());
    assert_eq!(rig.pump.step(), Flow::Idle);
    rig.link();
    assert_eq!(rig.pump.step(), Flow::Idle);
    assert!(rig.sent.lock().unwrap().is_empty());
}

#[test]
fn pump_reports_a_lost_pad_and_goes_back_to_idle() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 10, 0.004)).end(start + 0.05);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    assert_eq!(rig.run(), Flow::Idle);
    let events = rig.events();
    assert!(
        matches!(events.as_slice(), [PumpEvent::PadLost(m)] if m.contains("unplugged")),
        "{events:?}"
    );
    assert!(!rig.sup.shared().pad_present() && rig.pump.has_link());
    // the live view goes back to neutral and keeps the report count
    assert_eq!(rig.sup.live().reports, 10);
    assert_eq!(rig.sup.live().raw_len, 0);
    // a replacement pad is picked up from the hand-off ring
    let dev2 = FakeHid::new(&rig.clock, times(rig.clock.now(), 5, 0.004));
    let setup2 = dualsense_usb(&rig.clock, &dev2);
    rig.pad(&dev2, setup2);
    assert_eq!(rig.run(), Flow::Idle);
    assert_eq!(rig.sup.shared().counters().reports, 15);
    // the first report of the new pad has no interval
    let mut samples = Vec::new();
    rig.sup.drain_samples(|s| samples.push(s));
    assert!(samples[10].interval_opt().is_none() && samples[11].interval_opt().is_some());
}

#[test]
fn drop_pad_and_drop_link_release_them() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 100, 0.004)).end(start + 5.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.pump.step();
    ok(rig.sup.hand_off(Handoff::DropLink));
    rig.pump.step();
    assert!(!rig.pump.has_link() && rig.pump.has_pad());
    ok(rig.sup.hand_off(Handoff::DropPad));
    assert_eq!(rig.pump.step(), Flow::Idle);
    assert!(!rig.pump.has_pad());
    assert!(rig.events().is_empty()); // a dropped device is not a lost one
}

// ----------------------------------------------------------------- settings

#[test]
fn conv_settings_apply_live_and_survive_a_new_pad() {
    let mut rig = Rig::new();
    let start = rig.start();
    let cross = |_: usize| {
        DsReport {
            b0: 0x28,
            accel: [0, 8192, 0],
            ..Default::default()
        }
        .build()
    };
    let dev = FakeHid::new(&rig.clock, times(start, 40, 0.004))
        .make(cross)
        .end(start + 1.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    for _ in 0..10 {
        rig.pump.step();
    }
    rig.ctl(InputCtl::Conv(ConvSettings {
        layout: Layout::Label,
        ..ConvSettings::default()
    }));
    for _ in 0..10 {
        rig.pump.step();
    }
    let inputs = rig.inputs();
    assert_eq!(inputs[9].1[0], 0x04); // positional: Cross -> B
    assert_eq!(inputs[10].1[0], 0x08); // label: Cross -> A, from the very next report
                                       // a new pad starts with the latest settings, not the ones it was set up with
    let dev2 = FakeHid::new(&rig.clock, times(rig.clock.now(), 5, 0.004)).make(cross);
    let setup2 = dualsense_usb(&rig.clock, &dev2);
    rig.pad(&dev2, setup2);
    rig.pump.step();
    assert_eq!(rig.inputs().last().unwrap().1[0], 0x08);
}

// ------------------------------------------------------------------- rumble

#[test]
fn a_dualsense_rumbles_on_the_motors_the_esp32_asks_for() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 20, 0.004)).end(start + 1.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.link_shared.set_motors(10, 20);
    rig.run();
    assert_eq!(dev.rumble_writes()[0], (10, 20));
    let w = dev.writes();
    assert_eq!((w[0].len(), w[0][0]), (DS_RUMBLE_LEN, 0x02));
    assert_eq!(
        rig.sup.shared().counters().rumble_writes as usize,
        dev.writes().len()
    );
}

#[test]
fn rumble_is_refreshed_every_250ms_and_stops_after_3s_of_esp32_silence() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 1500, 0.004)).end(start + 7.0); // 6 s of pad
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.link_shared.set_motors(100, 50);
    rig.run();
    let w = dev.rumble_writes();
    let nonzero = w.iter().filter(|m| **m == (100, 50)).count();
    assert!((11..=13).contains(&nonzero), "{nonzero} refreshes in 3 s");
    assert_eq!(w.iter().filter(|m| **m == (0, 0)).count(), 1, "{w:?}"); // one stop, not a stream
    assert_eq!(w.last(), Some(&(0, 0)));
}

#[test]
fn rumble_goes_on_while_the_esp32_keeps_talking() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 1500, 0.004)).end(start + 7.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.link_shared.set_motors(100, 50);
    let (shared, clock) = (Arc::clone(&rig.link_shared), Arc::clone(&rig.clock));
    rig.clock.add_hook(move || shared.set_last_rx(clock.now()));
    rig.run();
    let w = dev.rumble_writes();
    assert!(w.iter().filter(|m| **m == (100, 50)).count() >= 22);
    assert_eq!(w.iter().filter(|m| **m == (0, 0)).count(), 1); // only the stop at the end
}

#[test]
fn the_user_can_switch_rumble_off_live() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 100, 0.004)).end(start + 1.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.link_shared.set_motors(100, 50);
    for _ in 0..20 {
        rig.pump.step();
    }
    assert_eq!(dev.rumble_writes(), vec![(100, 50)]);
    rig.ctl(InputCtl::Conv(ConvSettings {
        rumble: false,
        ..ConvSettings::default()
    }));
    rig.run();
    assert_eq!(dev.rumble_writes(), vec![(100, 50), (0, 0)]); // stopped once, never restarted
}

#[test]
fn a_refused_output_report_turns_rumble_off_for_that_pad_with_one_event() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 100, 0.004)).end(start + 1.0);
    dev.fail_writes(true);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.link_shared.set_motors(100, 50);
    rig.run();
    let events = rig.events();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, PumpEvent::RumbleFailed(_)))
            .count(),
        1,
        "{events:?}"
    );
    assert_eq!(rig.sup.shared().counters().reports, 100); // the pad itself kept flowing
}

#[test]
fn a_stopped_pump_zeroes_the_motors() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 100, 0.004)).end(start + 1.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.link_shared.set_motors(255, 255);
    for _ in 0..10 {
        rig.pump.step();
    }
    ok(rig.sup.hand_off(Handoff::DropPad));
    rig.pump.step();
    assert_eq!(dev.rumble_writes(), vec![(255, 255), (0, 0)]);
}

// -------------------------------------------------------------- Scuf Omega

fn omega_entries() -> Vec<HidEntry> {
    let base = HidEntry {
        path: String::new(),
        vid: 0x1B1C,
        pid: 0x3A29,
        product: Some("SCUF OMEGA WIRELESS RECEIVER".to_string()),
        manufacturer: Some("Corsair".to_string()),
        usage_page: 0,
        usage: 0,
        bus: Bus::Usb,
    };
    vec![
        HidEntry {
            path: "vendor-ff42".into(),
            usage_page: 0xFF42,
            usage: 1,
            ..base.clone()
        },
        HidEntry {
            path: "gamepad".into(),
            usage_page: 1,
            usage: 5,
            ..base.clone()
        },
        HidEntry {
            path: "vendor-fff0".into(),
            usage_page: 0xFFF0,
            usage: 0x40,
            ..base
        },
    ]
}

#[test]
fn the_omega_pump_never_writes_to_the_pad_whatever_the_esp32_asks() {
    let mut rig = Rig::new();
    let start = rig.start();
    // the measured at-rest values: gyro about (30, 4, 60), accel about (-333, 8178, 2034)
    let dev = FakeHid::new(&rig.clock, times(start, 300, 0.004))
        .make(|_| {
            DsReport {
                gyro: [30, 4, 60],
                accel: [-333, 8178, 2034],
                ..Default::default()
            }
            .build()
        })
        .without_features() // what Windows says for feature 0x05 on this device
        .end(start + 2.0);
    let mut backend = FakeHidBackend::new(omega_entries()).with_device("gamepad", dev.clone());
    let opened =
        open_pad(&mut backend, rig.clock.as_ref(), &PadOpenOptions::default()).expect("opens");
    assert_eq!(backend.opened, vec!["gamepad"]); // only the gamepad interface, never a vendor page
    assert!(!opened.setup.has_motors && !opened.setup.rumble_capable());
    ok(rig.sup.hand_off(Handoff::Pad(opened.port, opened.setup)));
    rig.link();
    rig.link_shared.set_motors(255, 255);
    rig.run();
    assert!(dev.writes().is_empty());
    let inputs = rig.inputs();
    assert!(inputs.len() >= 300);
    // the nominal scales turn the rest sample into about 1 G on the Switch's Z axis
    let [_, ay, az, ..] = imu_of(&inputs.last().unwrap().1)[0];
    assert!(
        (3700..4100).contains(&az) && ay.abs() < 600,
        "az {az} ay {ay}"
    );
    assert_eq!(rig.sup.shared().counters().rumble_writes, 0);
}

// ------------------------------------------------------------ event ring etc.

#[test]
fn reports_that_never_parse_warn_once_after_20() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 60, 0.004))
        .make(|_| vec![0x99, 1, 2, 3])
        .end(start + 1.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.run();
    let events = rig.events();
    let warnings: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, PumpEvent::NotParsing { .. }))
        .collect();
    assert_eq!(warnings.len(), 1);
    assert_eq!(
        warnings[0],
        &PumpEvent::NotParsing {
            format: Format::DualSense,
            first_byte: 0x99,
            len: 4
        }
    );
    assert_eq!(rig.sup.shared().counters().unparsed, 60);
    assert!(rig.sent.lock().unwrap().is_empty()); // nothing to send without a parsed state
}

#[test]
fn a_pad_that_never_reports_gets_a_notice_every_5_seconds() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, vec![]).end(start + 12.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.run();
    let n = rig
        .events()
        .iter()
        .filter(|e| **e == PumpEvent::NoReports)
        .count();
    assert_eq!(n, 2, "notices at about 5 s and 10 s");
}

#[test]
fn a_supervisor_that_never_drains_loses_samples_not_time() {
    let mut rig = Rig::new();
    let start = rig.start();
    let dev = FakeHid::new(&rig.clock, times(start, 5000, 0.004)).end(start + 21.0);
    let setup = dualsense_usb(&rig.clock, &dev);
    rig.pad(&dev, setup);
    rig.link();
    rig.run();
    let c = rig.sup.shared().counters();
    assert_eq!(c.reports, 5000);
    assert_eq!(c.samples_dropped, 5000 - 4096);
    assert_eq!(rig.sup.drain_samples(|_| {}), 4096);
}

// ------------------------------------------------------------------ the thread

fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !cond() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn the_input_thread_runs_the_pump_and_ends_cleanly() {
    let clock = Arc::new(VirtualClock::new());
    let (ends, mut sup) = input_channel();
    let c: Arc<dyn Clock> = clock.clone();
    let thread = spawn_input(c, ends, PriorityPref::Mmcss).expect("spawn");
    let shared = Arc::clone(sup.shared());
    wait_for("the thread to start", || shared.is_running());
    assert!(
        shared.priority().is_some(),
        "the applied scheduling mode is published"
    );

    let start = clock.now();
    let dev = FakeHid::new(&clock, times(start, 200, 0.004)).end(start + 1.0);
    let setup = dualsense_usb(&clock, &dev);
    let sent: Sent = Arc::default();
    let writer = CaptureLink {
        clock: Arc::clone(&clock),
        sent: Arc::clone(&sent),
        stop_after: None,
        fail: Arc::default(),
    };
    // hand-off while the thread idles: the push wakes it
    ok(sup.hand_off(Handoff::Link(
        Box::new(writer),
        Arc::new(LinkShared::new(start)),
    )));
    ok(sup.hand_off(Handoff::Pad(Box::new(dev.clone()), setup)));
    let mut events = Vec::new();
    wait_for("the pad to be lost at its end", || {
        sup.drain_events(|e| events.push(e));
        events.iter().any(|e| matches!(e, PumpEvent::PadLost(_)))
    });
    assert!(sent.lock().unwrap().len() >= 200);
    assert_eq!(shared.counters().reports, 200);
    assert!(thread.stop_and_join().is_ok());
    sup.drain_events(|e| events.push(e));
    assert!(events.contains(&PumpEvent::Exited { panic: None }));
    assert!(!shared.is_running());
}

struct PanickingPad;

impl HidPort for PanickingPad {
    fn read(&mut self, _: &mut [u8], _: i32) -> Result<usize, PadLost> {
        panic!("boom");
    }
    fn write(&mut self, r: &[u8]) -> Result<usize, PadLost> {
        Ok(r.len())
    }
    fn get_feature_report(&mut self, _: &mut [u8]) -> Result<usize, PadLost> {
        Err(PadLost("none".to_string()))
    }
}

#[test]
fn a_panic_in_the_input_thread_ends_it_with_an_event_not_the_process() {
    let clock = Arc::new(VirtualClock::new());
    let (ends, mut sup) = input_channel();
    let c: Arc<dyn Clock> = clock.clone();
    let thread = spawn_input(c, ends, PriorityPref::Normal).expect("spawn");
    let dev = FakeHid::new(&clock, vec![]);
    let setup = dualsense_usb(&clock, &dev);
    ok(sup.hand_off(Handoff::Pad(Box::new(PanickingPad), setup)));
    let mut events = Vec::new();
    wait_for("the thread to end", || {
        sup.drain_events(|e| events.push(e));
        events.iter().any(|e| matches!(e, PumpEvent::Exited { .. }))
    });
    assert!(events.contains(&PumpEvent::Exited {
        panic: Some("boom".to_string())
    }));
    assert!(thread.join().is_ok());
    assert!(!sup.shared().is_running());
}
