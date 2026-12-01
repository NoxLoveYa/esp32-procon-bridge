//! Hot-path rule 1 (design section 4.3): no heap allocation after setup. The real `bridge-input` thread
//! runs 10 000 reports after a warm-up with a counting global allocator; the count of allocations made by
//! that thread in the measured window must be 0.
//!
//! The allocator only counts on a thread that switched counting on (the fake pad does it from inside its
//! own `read`, on the pump thread), so the harness, the supervisor side and other tests never count. The
//! fake pad, writer and clock allocate nothing themselves.
//!
//! This binary covers the input path (WP3) and the RX decode path (WP4): the real `bridge-rx` thread
//! decodes 10 000 chunks of a byte stream with every frame type in it (PONG, STATUS in all states, STATS
//! of 26 and 24 bytes, LOG, the boot line, RUMBLE, garbage, a bad CRC) and must allocate nothing. The two
//! tests share the counter, so they run one after the other.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bridge_core::io::{
    ByteReader, Clock, FrameWriter, Handoff, HidPort, InputCtl, LinkLost, LinkShared,
    MonotonicClock, PadLost, PadSetup, RxEvent,
};
use bridge_core::parse::{parse_calibration, Format};
use bridge_core::pump::spawn_input;
use bridge_core::rx::spawn_rx;
use bridge_core::sys::PriorityPref;
use bridge_core::telemetry::{input_channel, PumpEvent};
use bridge_core::testkit::{CalReport, DsReport};
use bridge_core::ConvSettings;
use procon_protocol::{encode_frame_vec, T_LOG, T_PONG, T_RUMBLE, T_STATS, T_STATUS};

static ALLOCS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
}

fn count() {
    // `try_with`: allocations during thread teardown must not panic.
    if COUNTING.try_with(Cell::get).unwrap_or(false) {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
    }
}

struct Counting;

// SAFETY: every method forwards to `System`, only adding a counter.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        System.alloc(layout)
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        System.alloc_zeroed(layout)
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count();
        System.realloc(ptr, layout, new_size)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

const WARMUP: usize = 2_000;
const MEASURED: usize = 10_000;

/// A clock the fake pad moves by hand: 4 ms per report, like the real pad.
struct StepClock(AtomicU64);

impl StepClock {
    fn advance(&self, seconds: f64) {
        let mut cur = self.0.load(Ordering::Acquire);
        while let Err(seen) = self.0.compare_exchange_weak(
            cur,
            (f64::from_bits(cur) + seconds).to_bits(),
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            cur = seen;
        }
    }
}

impl Clock for StepClock {
    fn now(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Acquire))
    }
}

/// 256 different DualSense reports (sticks, buttons, IMU) played round robin with a running sensor
/// timestamp; no allocation in `read` or `write`.
struct FakePad {
    clock: Arc<StepClock>,
    link: Arc<LinkShared>,
    variants: Vec<[u8; 64]>,
    n: usize,
    done: Arc<AtomicBool>,
    rumble_writes: Arc<AtomicUsize>,
}

impl HidPort for FakePad {
    fn read(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, PadLost> {
        let i = self.n;
        self.n += 1;
        if i == WARMUP {
            COUNTING.with(|c| c.set(true));
        }
        if i == WARMUP + MEASURED {
            COUNTING.with(|c| c.set(false));
            self.done.store(true, Ordering::Release);
        }
        let report = &self.variants[i % self.variants.len()];
        buf[..64].copy_from_slice(report);
        let ts = (i as u32).wrapping_mul(12_000); // 4 ms in 1/3 us ticks
        buf[28..32].copy_from_slice(&ts.to_le_bytes());
        self.clock.advance(0.004);
        // The ESP32 "talks" and changes the motors now and then, so rumble writes are in the window.
        self.link.set_last_rx(self.clock.now());
        if i.is_multiple_of(500) {
            self.link.set_motors((i % 251) as u8, (i % 13) as u8);
        }
        Ok(64)
    }

    fn write(&mut self, report: &[u8]) -> Result<usize, PadLost> {
        self.rumble_writes.fetch_add(1, Ordering::Relaxed);
        Ok(report.len())
    }

    fn get_feature_report(&mut self, _buf: &mut [u8]) -> Result<usize, PadLost> {
        Err(PadLost("none".to_string()))
    }
}

struct CountingWriter(Arc<AtomicUsize>);

impl FrameWriter for CountingWriter {
    fn write(&mut self, bytes: &[u8]) -> Result<(), LinkLost> {
        assert!(bytes.len() == 50 || bytes.len() == 59);
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

fn variants() -> Vec<[u8; 64]> {
    (0..256usize)
        .map(|i| {
            let v = DsReport {
                lx: i as u8,
                ly: (255 - i) as u8,
                rx: (i * 3) as u8,
                ry: (i * 5) as u8,
                l2: (i * 7) as u8,
                r2: (i * 11) as u8,
                b0: 0x08 | ((i as u8) << 4),
                b1: i as u8,
                b2: (i % 4) as u8,
                gyro: [(i as i16 - 128) * 9, (i as i16 * 7) % 500, -(i as i16) * 3],
                accel: [(i as i16 - 128) * 20, 8192 - (i as i16), (i as i16) * 5],
                ..Default::default()
            }
            .build();
            let mut a = [0u8; 64];
            a.copy_from_slice(&v);
            a
        })
        .collect()
}

/// The tests of this binary use one counter: one at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

#[test]
fn pump_makes_0_allocations_after_warm_up() {
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    ALLOCS.store(0, Ordering::SeqCst);
    // The harness works: a counted thread sees its own allocations.
    COUNTING.with(|c| c.set(true));
    let v = std::hint::black_box(vec![0u8; 64]);
    COUNTING.with(|c| c.set(false));
    drop(v);
    assert!(
        ALLOCS.swap(0, Ordering::SeqCst) >= 1,
        "the counting allocator does not count"
    );

    let clock = Arc::new(StepClock(AtomicU64::new(1000.0f64.to_bits())));
    let link = Arc::new(LinkShared::new(clock.now()));
    let done = Arc::new(AtomicBool::new(false));
    let rumble_writes = Arc::new(AtomicUsize::new(0));
    let frames = Arc::new(AtomicUsize::new(0));
    let pad = FakePad {
        clock: Arc::clone(&clock),
        link: Arc::clone(&link),
        variants: variants(),
        n: 0,
        done: Arc::clone(&done),
        rumble_writes: Arc::clone(&rumble_writes),
    };
    let setup = PadSetup {
        format: Format::DualSense,
        bluetooth: false,
        vid: 0x054C,
        pid: 0x0CE6,
        // a calibrated pad: the float path of the IMU conversion runs with real scales
        calibration: parse_calibration(&CalReport::default().build(), false),
        has_motors: true,
        conv: ConvSettings::default(),
    };

    let (ends, mut sup) = input_channel();
    let c: Arc<dyn Clock> = clock.clone();
    let thread = spawn_input(c, ends, PriorityPref::Mmcss).expect("spawn");
    // PINGs on: the PING+INPUT path is part of the hot loop too
    assert!(sup.send(InputCtl::Ping(true)).is_ok());
    assert!(sup
        .hand_off(Handoff::Link(
            Box::new(CountingWriter(Arc::clone(&frames))),
            link
        ))
        .is_ok());
    assert!(sup.hand_off(Handoff::Pad(Box::new(pad), setup)).is_ok());

    let start = Instant::now();
    while !done.load(Ordering::Acquire) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the pump did not finish"
        );
        // the supervisor side drains like its 30 Hz tick does (not counted: another thread)
        sup.drain_samples(|_| {});
        sup.drain_events(|_| {});
        let _ = sup.live();
        std::thread::sleep(Duration::from_millis(2));
    }
    let allocations = ALLOCS.load(Ordering::SeqCst);
    assert!(thread.stop_and_join().is_ok());
    let mut events = Vec::new();
    sup.drain_events(|e| events.push(e));
    assert!(
        events
            .iter()
            .all(|e| matches!(e, PumpEvent::Exited { panic: None })),
        "{events:?}"
    );

    let reports = sup.shared().counters().reports as usize;
    assert!(reports >= WARMUP + MEASURED, "{reports} reports");
    assert!(frames.load(Ordering::Relaxed) >= WARMUP + MEASURED);
    assert!(
        rumble_writes.load(Ordering::Relaxed) > 20,
        "rumble writes ran in the window"
    );
    println!(
        "{allocations} allocations after warm-up ({WARMUP} reports), over {MEASURED} reports \
         ({} frames written, {} rumble writes)",
        frames.load(Ordering::Relaxed),
        rumble_writes.load(Ordering::Relaxed)
    );
    assert_eq!(allocations, 0, "the pump allocated on the hot path");
}

// ------------------------------------------------------------------ RX path

const RX_WARMUP: usize = 2_000;
const RX_MEASURED: usize = 10_000;

/// One round of everything the ESP32 can say, in frames and noise.
fn rx_unit() -> Vec<u8> {
    let mut v = Vec::new();
    for token in 1..=16u32 {
        let mut pong = token.to_le_bytes().to_vec();
        pong.extend((token * 1000).to_le_bytes());
        v.extend(encode_frame_vec(T_PONG, &pong).unwrap());
    }
    for state in 0..5u8 {
        v.extend(encode_frame_vec(T_STATUS, &[state, state << 4 | 1]).unwrap());
        v.extend(
            encode_frame_vec(T_RUMBLE, &[0x00, 0x01, 0x40, 0x40 + 50 + state].repeat(2)).unwrap(),
        );
    }
    let stats: Vec<u8> = [250u16, 3, 251, 310, 1200, 2100, 4100, 0, 8, 1, 2, 1, 32]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    v.extend(encode_frame_vec(T_STATS, &stats).unwrap());
    v.extend(encode_frame_vec(T_STATS, &[0; 24]).unwrap()); // an older firmware's STATS
    v.extend(encode_frame_vec(T_LOG, b"cfg 0x01=8").unwrap());
    v.extend(encode_frame_vec(T_LOG, b"cfg 0x02 rejected").unwrap());
    v.extend(encode_frame_vec(T_LOG, b"procon-bridge 0.2.0 boot, reset reason 1").unwrap());
    v.extend(encode_frame_vec(T_LOG, b"bt: connected").unwrap());
    v.extend(b"ESP-ROM:esp32-2018 boot text\r\n\xA5\xA5\x5A"); // garbage and a lone sync byte
    let mut bad = encode_frame_vec(T_STATUS, &[3, 0]).unwrap();
    *bad.last_mut().unwrap() ^= 0xFF; // bad CRC
    v.extend(bad);
    v
}

/// Serves the stream in chunks of varying size; switches counting on for the RX thread (its own thread)
/// for the measured window. Every PONG finds its token in the ping table.
struct StreamReader {
    stream: Vec<u8>,
    pos: usize,
    n: usize,
    shared: Arc<LinkShared>,
    clock: Arc<dyn Clock>,
    done: Arc<AtomicBool>,
}

impl ByteReader for StreamReader {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, LinkLost> {
        const SIZES: [usize; 8] = [1, 3, 7, 13, 64, 200, 512, 5];
        let i = self.n;
        self.n += 1;
        if i == RX_WARMUP {
            COUNTING.with(|c| c.set(true));
        }
        if i == RX_WARMUP + RX_MEASURED {
            COUNTING.with(|c| c.set(false));
            self.done.store(true, Ordering::Release);
        }
        if self.done.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(2));
            return Ok(0);
        }
        let now = self.clock.now();
        for token in 1..=16u32 {
            self.shared.pings.insert(token, now);
        }
        let want = SIZES[i % SIZES.len()].min(buf.len());
        for slot in buf.iter_mut().take(want) {
            *slot = self.stream[self.pos];
            self.pos = (self.pos + 1) % self.stream.len();
        }
        Ok(want)
    }
}

#[test]
fn rx_makes_0_allocations_after_warm_up() {
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    ALLOCS.store(0, Ordering::SeqCst);
    let clock: Arc<dyn Clock> = Arc::new(MonotonicClock::new());
    let shared = Arc::new(LinkShared::new(clock.now()));
    let done = Arc::new(AtomicBool::new(false));
    let closing = Arc::new(AtomicBool::new(false));
    let reader = StreamReader {
        stream: rx_unit(),
        pos: 0,
        n: 0,
        shared: Arc::clone(&shared),
        clock: Arc::clone(&clock),
        done: Arc::clone(&done),
    };
    let (thread, mut events) = spawn_rx(
        Box::new(reader),
        Arc::clone(&shared),
        clock,
        Arc::clone(&closing),
    )
    .expect("spawn rx");

    // the supervisor side drains like its tick does (another thread: not counted)
    let (mut rtt, mut status, mut stats, mut bad_len, mut log, mut boot) = (0, 0, 0, 0, 0, 0);
    let start = Instant::now();
    while !done.load(Ordering::Acquire) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the RX thread did not finish"
        );
        while let Ok(e) = events.pop() {
            match e {
                RxEvent::Rtt(_) => rtt += 1,
                RxEvent::Status { .. } => status += 1,
                RxEvent::Stats(_) => stats += 1,
                RxEvent::BadStatsLen(_) => bad_len += 1,
                RxEvent::Log { .. } => log += 1,
                RxEvent::Boot { .. } => boot += 1,
                RxEvent::Rumble(_) => {}
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let allocations = ALLOCS.load(Ordering::SeqCst);
    closing.store(true, Ordering::Release);
    assert!(thread.join(), "the RX thread ends after the link is closed");
    assert!(!shared.has_error());
    println!(
        "{allocations} allocations after warm-up ({RX_WARMUP} reads), over {RX_MEASURED} reads \
         (events seen: {rtt} rtt, {status} status, {stats} stats, {bad_len} bad-len stats, {log} log, {boot} boot)"
    );
    for (name, n) in [
        ("rtt", rtt),
        ("status", status),
        ("stats", stats),
        ("bad-length stats", bad_len),
        ("log", log),
        ("boot", boot),
    ] {
        assert!(n > 0, "the stream never produced a {name} event");
    }
    assert_eq!(allocations, 0, "the RX decode path allocated");
}
