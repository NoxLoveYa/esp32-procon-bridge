//! The `bridge-rx` loop: `FrameDecoder` over a [`ByteReader`], PONG time stamp through the ping table,
//! STATUS/STATS/LOG/RUMBLE into [`LinkShared`] and the [`RxEvent`] ring. Port of `SerialLink._rx_loop`
//! and `_dispatch` in the Python bridge.
//!
//! Hot-path rules (design section 4.3) hold for [`RxCore::feed`]: no allocation, no lock, no logging. A
//! LOG line travels as a fixed `[u8; 255]`; the supervisor turns it into text and logs it. What the
//! supervisor needs *now* (STATUS count and state, motors, last frame time, error) is in atomics;
//! what it needs *in order* (RTT, STATS, LOG) goes through the event ring. A full ring drops the event and
//! counts it ([`RxCounters::events_dropped`]); the input thread never depends on the ring.

use std::any::Any;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use procon_protocol::{
    parse_info, parse_pong, parse_stats, parse_status, FrameDecoder, PONG_LEN, RUMBLE_LEN,
    STATE_STREAMING, STATS_LEN, STATUS_LEN, T_INFO, T_LOG, T_PONG, T_RUMBLE, T_STATS, T_STATUS,
};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::io::{ByteReader, Clock, InfoEvent, LinkShared, RxEvent, RX_RING_CAPACITY};
use crate::rumble::rumble_to_motors;
use crate::sys;

/// Bytes one read asks for (and the most the decoder is fed per call).
pub const READ_BYTES: usize = 512;
/// Start of the firmware's boot LOG: `procon-bridge x.y.z boot, reset reason n`.
const BOOT_PREFIX: &[u8] = b"procon-bridge ";
/// How long [`RxThread::join`] waits for the thread after the link was closed.
pub const JOIN_TIMEOUT: Duration = Duration::from_secs(2);

/// Counters of the RX side, read by the supervisor.
#[derive(Debug, Default)]
pub struct RxCounters {
    /// CRC-valid frames received.
    pub frames: AtomicU64,
    /// Events lost because the ring was full.
    pub events_dropped: AtomicU64,
    /// Bytes the decoder threw away (garbage, bad CRC, stale partial frames).
    pub garbage_bytes: AtomicU64,
}

/// The decoder and dispatcher, separate from the thread so tests and the no-allocation test can feed it
/// directly.
pub struct RxCore {
    decoder: FrameDecoder,
    events: Producer<RxEvent>,
    shared: Arc<LinkShared>,
    counters: Arc<RxCounters>,
}

impl RxCore {
    pub fn new(
        events: Producer<RxEvent>,
        shared: Arc<LinkShared>,
        counters: Arc<RxCounters>,
    ) -> Self {
        RxCore {
            decoder: FrameDecoder::new(),
            events,
            shared,
            counters,
        }
    }

    /// Bytes read at `now` (seconds on the bridge clock).
    pub fn feed(&mut self, data: &[u8], now: f64) {
        let RxCore {
            decoder,
            events,
            shared,
            counters,
        } = self;
        for chunk in data.chunks(READ_BYTES) {
            decoder.feed(chunk, now, |ftype, payload| {
                counters.frames.fetch_add(1, Ordering::Relaxed);
                dispatch(shared, events, counters, ftype, payload, now);
            });
        }
        counters
            .garbage_bytes
            .store(decoder.dropped_bytes(), Ordering::Relaxed);
    }

    /// A read timed out: let the decoder drop a stale partial frame.
    pub fn idle(&mut self, now: f64) {
        self.feed(&[], now);
    }
}

fn push(events: &mut Producer<RxEvent>, counters: &RxCounters, event: RxEvent) {
    if events.push(event).is_err() {
        counters.events_dropped.fetch_add(1, Ordering::Relaxed);
    }
}

/// Python `SerialLink._dispatch`.
fn dispatch(
    shared: &LinkShared,
    events: &mut Producer<RxEvent>,
    counters: &RxCounters,
    ftype: u8,
    payload: &[u8],
    now: f64,
) {
    shared.set_last_rx(now);
    match ftype {
        T_PONG if payload.len() == PONG_LEN => {
            if let Ok((token, _esp_us)) = parse_pong(payload) {
                if let Some(sent) = shared.pings.take(token) {
                    push(events, counters, RxEvent::Rtt(now - sent));
                }
            }
        }
        T_STATS if payload.len() == STATS_LEN => {
            if let Ok(stats) = parse_stats(payload) {
                push(events, counters, RxEvent::Stats(stats));
            }
        }
        // An older firmware's STATS are shorter: the supervisor warns once.
        T_STATS => push(
            events,
            counters,
            RxEvent::BadStatsLen(payload.len().min(255) as u8),
        ),
        T_RUMBLE if payload.len() == RUMBLE_LEN => {
            if let Ok((large, small)) = rumble_to_motors(payload) {
                shared.set_motors(large, small);
            }
        }
        T_STATUS if payload.len() == STATUS_LEN => {
            if let Ok((state, leds)) = parse_status(payload) {
                if state != STATE_STREAMING {
                    shared.set_motors(0, 0); // Switch link gone or not up: never leave a motor running
                }
                shared.push_status(state, leds);
                push(events, counters, RxEvent::Status { state, leds });
            }
        }
        // INFO (protocol revision 2): decoded into fixed arrays, no allocation. The supervisor decides what it
        // means (board, version, implementation); a frame that does not parse is reported, not guessed at.
        T_INFO => match parse_info(payload) {
            Ok(info) => push(events, counters, RxEvent::Info(InfoEvent::from_info(&info))),
            Err(_) => push(
                events,
                counters,
                RxEvent::BadInfo(payload.len().min(255) as u8),
            ),
        },
        T_LOG if !payload.is_empty() => {
            if payload.starts_with(b"cfg ") {
                shared.cfg_replies.fetch_add(1, Ordering::Relaxed);
            }
            if let Some(rest) = payload.strip_prefix(BOOT_PREFIX) {
                let end = rest.iter().position(|b| *b == b' ').unwrap_or(rest.len());
                let n = end.min(16);
                let mut version = [0u8; 16];
                version[..n].copy_from_slice(&rest[..n]);
                push(
                    events,
                    counters,
                    RxEvent::Boot {
                        version_len: n as u8,
                        version,
                    },
                );
            }
            push(events, counters, RxEvent::log(payload));
        }
        _ => {}
    }
}

/// The running `bridge-rx` thread.
pub struct RxThread {
    handle: JoinHandle<()>,
    pub counters: Arc<RxCounters>,
    panic: Arc<Mutex<Option<String>>>,
}

impl RxThread {
    /// The thread has ended (the read failed, the link was closed, or it panicked).
    pub fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }

    /// The panic message when the thread panicked.
    pub fn panic_message(&self) -> Option<String> {
        self.panic.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Wait for the thread to end after the link was closed, at most [`JOIN_TIMEOUT`]. `false` when it
    /// is still running (it is then detached: a read stuck in a driver cannot be interrupted).
    pub fn join(self) -> bool {
        let start = Instant::now();
        while !self.handle.is_finished() {
            if start.elapsed() > JOIN_TIMEOUT {
                return false;
            }
            thread::sleep(Duration::from_millis(2));
        }
        let _ = self.handle.join();
        true
    }
}

/// Start `bridge-rx` on `reader`. `closing` is the flag of the link's [`crate::link::LinkCloser`]: an
/// error that arrives after it was set is the close, not a failure. The returned consumer is the
/// supervisor's end of the event ring.
pub fn spawn_rx(
    reader: Box<dyn ByteReader>,
    shared: Arc<LinkShared>,
    clock: Arc<dyn Clock>,
    closing: Arc<AtomicBool>,
) -> io::Result<(RxThread, Consumer<RxEvent>)> {
    let (producer, consumer) = RingBuffer::new(RX_RING_CAPACITY);
    let counters = Arc::new(RxCounters::default());
    let panic = Arc::new(Mutex::new(None));
    let core = RxCore::new(producer, Arc::clone(&shared), Arc::clone(&counters));
    let panic_slot = Arc::clone(&panic);
    let handle = thread::Builder::new()
        .name("bridge-rx".to_string())
        .spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                run_rx(reader, core, &*clock, &shared, &closing)
            }));
            if let Err(p) = outcome {
                *panic_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(panic_text(p.as_ref()));
                shared.set_error();
            }
        })?;
    Ok((
        RxThread {
            handle,
            counters,
            panic,
        },
        consumer,
    ))
}

fn run_rx(
    mut reader: Box<dyn ByteReader>,
    mut core: RxCore,
    clock: &dyn Clock,
    shared: &LinkShared,
    closing: &AtomicBool,
) {
    sys::tune_rx_thread();
    let mut buf = [0u8; READ_BYTES];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => core.idle(clock.now()),
            Ok(n) => core.feed(&buf[..n], clock.now()),
            Err(_) => {
                // Not while closing: then the error is only the read being cancelled.
                if !closing.load(Ordering::Acquire) {
                    shared.set_error();
                }
                return;
            }
        }
        if closing.load(Ordering::Acquire) {
            return;
        }
    }
}

fn panic_text(p: &(dyn Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::StatusSnapshot;
    use procon_protocol::{encode_frame_vec, T_INFO, T_INPUT};

    fn stats_payload() -> Vec<u8> {
        // accepted refused inputs wait_avg wait_max enq_avg enq_max sniff gap mode gyro allow eff
        [250u16, 3, 251, 310, 1200, 2100, 4100, 0, 8, 1, 2, 1, 32]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect()
    }

    fn core() -> (RxCore, Consumer<RxEvent>, Arc<LinkShared>, Arc<RxCounters>) {
        let (p, c) = RingBuffer::new(RX_RING_CAPACITY);
        let shared = Arc::new(LinkShared::new(0.0));
        let counters = Arc::new(RxCounters::default());
        (
            RxCore::new(p, Arc::clone(&shared), Arc::clone(&counters)),
            c,
            shared,
            counters,
        )
    }

    fn events(c: &mut Consumer<RxEvent>) -> Vec<RxEvent> {
        std::iter::from_fn(|| c.pop().ok()).collect()
    }

    fn log_text(e: &RxEvent) -> Option<String> {
        match e {
            RxEvent::Log { len, text } => {
                Some(String::from_utf8_lossy(&text[..usize::from(*len)]).into_owned())
            }
            _ => None,
        }
    }

    #[test]
    fn a_pong_measures_the_round_trip_once() {
        let (mut rx, mut c, shared, _) = core();
        shared.pings.insert(7, 10.0);
        let mut pong = 7u32.to_le_bytes().to_vec();
        pong.extend(123_456u32.to_le_bytes());
        let frame = encode_frame_vec(T_PONG, &pong).unwrap();
        rx.feed(&frame, 10.0015);
        rx.feed(&frame, 10.002); // the same token again: nobody is waiting for it
        let mut other = 99u32.to_le_bytes().to_vec();
        other.extend(1u32.to_le_bytes());
        rx.feed(&encode_frame_vec(T_PONG, &other).unwrap(), 10.003); // a token nobody sent
        let ev = events(&mut c);
        assert_eq!(ev.len(), 1, "{ev:?}");
        match ev[0] {
            RxEvent::Rtt(r) => assert!((r - 0.0015).abs() < 1e-9, "{r}"),
            e => panic!("{e:?}"),
        }
        assert_eq!(shared.pings.pending(), 0);
        assert_eq!(shared.last_rx(), 10.003, "every frame moves last_rx");
    }

    #[test]
    fn stats_are_decoded_and_a_wrong_length_is_reported_not_decoded() {
        let (mut rx, mut c, ..) = core();
        rx.feed(&encode_frame_vec(T_STATS, &stats_payload()).unwrap(), 1.0);
        rx.feed(&encode_frame_vec(T_STATS, &[0; 24]).unwrap(), 1.0);
        rx.feed(&encode_frame_vec(T_STATS, &[0; 23]).unwrap(), 1.0);
        let ev = events(&mut c);
        assert_eq!(ev.len(), 3);
        let RxEvent::Stats(s) = ev[0] else {
            panic!("{:?}", ev[0])
        };
        assert_eq!(
            (s.accepted, s.refused, s.gap_ms, s.eff_gap_ms),
            (250, 3, 8, 32)
        );
        assert!(matches!(ev[1], RxEvent::BadStatsLen(24)));
        assert!(matches!(ev[2], RxEvent::BadStatsLen(23)));
    }

    #[test]
    fn a_status_other_than_streaming_stops_the_motors() {
        let (mut rx, mut c, shared, _) = core();
        // Python `test_status_other_than_streaming_stops_the_motors`
        let full = [0x00, 0x01, 0x40, 0x40 + 50].repeat(2);
        let rumble = encode_frame_vec(T_RUMBLE, &full).unwrap();
        for state in 0..4u8 {
            rx.feed(&rumble, 1.0);
            assert_eq!(shared.motors(), (255, 255));
            rx.feed(&encode_frame_vec(T_STATUS, &[4, 0]).unwrap(), 1.0);
            assert_eq!(shared.motors(), (255, 255), "streaming keeps rumbling");
            rx.feed(&encode_frame_vec(T_STATUS, &[state, 0]).unwrap(), 1.0);
            assert_eq!(shared.motors(), (0, 0), "state {state}");
        }
        // the firmware's neutral pattern
        let neutral = [0x00, 0x01, 0x40, 0x40].repeat(2);
        rx.feed(&rumble, 1.0);
        rx.feed(&encode_frame_vec(T_RUMBLE, &neutral).unwrap(), 1.0);
        assert_eq!(shared.motors(), (0, 0));
        assert_eq!(
            shared.status(),
            Some(StatusSnapshot {
                state: 3,
                leds: 0,
                count: 8
            })
        );
        assert!(events(&mut c)
            .iter()
            .all(|e| matches!(e, RxEvent::Status { .. })));
    }

    #[test]
    fn only_cfg_log_lines_count_as_replies() {
        let (mut rx, mut c, shared, _) = core();
        for text in ["cfg 0x01=8", "cfg 0x02 rejected", "bt: connected"] {
            rx.feed(&encode_frame_vec(T_LOG, text.as_bytes()).unwrap(), 1.0);
        }
        assert_eq!(shared.cfg_replies.load(Ordering::Relaxed), 2);
        let texts: Vec<String> = events(&mut c).iter().filter_map(log_text).collect();
        assert_eq!(texts, ["cfg 0x01=8", "cfg 0x02 rejected", "bt: connected"]);
    }

    #[test]
    fn the_boot_line_yields_the_firmware_version() {
        let (mut rx, mut c, ..) = core();
        let line = b"procon-bridge 0.2.0 boot, reset reason 1";
        rx.feed(&encode_frame_vec(T_LOG, line).unwrap(), 1.0);
        let ev = events(&mut c);
        assert_eq!(ev.len(), 2);
        let RxEvent::Boot {
            version_len,
            version,
        } = ev[0]
        else {
            panic!("{:?}", ev[0])
        };
        assert_eq!(&version[..usize::from(version_len)], b"0.2.0");
        assert_eq!(
            log_text(&ev[1]).as_deref(),
            Some("procon-bridge 0.2.0 boot, reset reason 1")
        );
    }

    /// The two example frames of `docs/PROTOCOL.md` (V2-DESIGN 4.4): the C firmware 0.3.0 and the Rust 0.4.0.
    const C_INFO: [u8; 37] = [
        0xA5, 0x5A, 0x25, 0x20, 0x01, 0x01, 0x00, 0x03, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00, 0x2D,
        0x01, 0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21, 0x0C, 0x65, 0x73, 0x70, 0x33, 0x32, 0x2D, 0x64,
        0x65, 0x76, 0x6B, 0x69, 0x74, 0x00, 0xC6,
    ];
    const RUST_INFO: [u8; 44] = [
        0xA5, 0x5A, 0x25, 0x27, 0x01, 0x02, 0x00, 0x04, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00, 0x2D,
        0x01, 0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21, 0x0C, 0x65, 0x73, 0x70, 0x33, 0x32, 0x2D, 0x64,
        0x65, 0x76, 0x6B, 0x69, 0x74, 0x07, 0x38, 0x39, 0x35, 0x30, 0x62, 0x38, 0x34, 0x7A,
    ];

    #[test]
    fn an_info_frame_is_decoded_into_an_event_without_a_log_line() {
        let (mut rx, mut c, shared, counters) = core();
        rx.feed(&C_INFO, 1.0);
        rx.feed(&RUST_INFO, 1.1);
        let ev = events(&mut c);
        assert_eq!(ev.len(), 2, "{ev:?}");
        let (RxEvent::Info(c_fw), RxEvent::Info(rust_fw)) = (ev[0], ev[1]) else {
            panic!("{ev:?}")
        };
        assert_eq!(
            (c_fw.implementation, c_fw.version, c_fw.protocol, c_fw.chip),
            (1, [0, 3, 0], 2, 0)
        );
        assert_eq!((c_fw.board_id(), c_fw.build_tag()), ("esp32-devkit", ""));
        assert_eq!(c_fw.chip_revision, 301);
        assert_eq!(c_fw.bd_addr, [0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21]);
        assert_eq!((rust_fw.implementation, rust_fw.version), (2, [0, 4, 0]));
        assert_eq!(rust_fw.build_tag(), "8950b84");
        assert_eq!(counters.frames.load(Ordering::Relaxed), 2);
        assert_eq!(shared.last_rx(), 1.1, "an INFO frame is a sign of life too");
    }

    #[test]
    fn an_info_that_does_not_parse_is_reported_not_guessed_at() {
        let (mut rx, mut c, ..) = core();
        // too short for the fixed part
        rx.feed(&encode_frame_vec(T_INFO, &[1, 1, 0, 3, 0]).unwrap(), 1.0);
        // a board id length of 0
        let mut bad = C_INFO[4..C_INFO.len() - 1].to_vec();
        bad[18] = 0;
        rx.feed(&encode_frame_vec(T_INFO, &bad).unwrap(), 1.0);
        // a board id with a capital letter
        let mut caps = C_INFO[4..C_INFO.len() - 1].to_vec();
        caps[19] = b'E';
        rx.feed(&encode_frame_vec(T_INFO, &caps).unwrap(), 1.0);
        let ev = events(&mut c);
        assert!(
            matches!(
                ev[..],
                [
                    RxEvent::BadInfo(5),
                    RxEvent::BadInfo(_),
                    RxEvent::BadInfo(_)
                ]
            ),
            "{ev:?}"
        );
    }

    #[test]
    fn a_newer_info_with_extra_fields_is_read_for_the_fields_this_app_knows() {
        // "Fields are only appended": trailing bytes and a layout version 2 are fine.
        let (mut rx, mut c, ..) = core();
        let mut payload = C_INFO[4..C_INFO.len() - 1].to_vec();
        payload[0] = 2;
        payload.extend([0xDE, 0xAD]);
        rx.feed(&encode_frame_vec(T_INFO, &payload).unwrap(), 1.0);
        let ev = events(&mut c);
        let [RxEvent::Info(i)] = ev[..] else {
            panic!("{ev:?}")
        };
        assert_eq!((i.layout, i.board_id()), (2, "esp32-devkit"));
    }

    #[test]
    fn frames_survive_garbage_and_arrive_in_small_pieces() {
        // Python `test_rx_thread_decodes_pong_stats_and_cfg_log_from_a_real_byte_stream`
        let (mut rx, mut c, shared, counters) = core();
        shared.pings.insert(41, 5.0);
        let mut pong = 41u32.to_le_bytes().to_vec();
        pong.extend(777u32.to_le_bytes());
        let mut stream = encode_frame_vec(T_PONG, &pong).unwrap();
        stream.extend(encode_frame_vec(T_STATS, &stats_payload()).unwrap());
        stream.extend(encode_frame_vec(T_LOG, b"cfg 0x03=2").unwrap());
        stream.extend(b"ESP-ROM boot text\r\n");
        stream.extend(encode_frame_vec(T_INPUT, &[0; 45]).unwrap()); // not a frame the PC acts on
        for piece in stream.chunks(7) {
            rx.feed(piece, 5.001);
        }
        let ev = events(&mut c);
        assert!(matches!(ev[0], RxEvent::Rtt(_)));
        assert!(matches!(ev[1], RxEvent::Stats(_)));
        assert_eq!(log_text(&ev[2]).as_deref(), Some("cfg 0x03=2"));
        assert_eq!(ev.len(), 3);
        assert_eq!(counters.frames.load(Ordering::Relaxed), 4);
        assert!(counters.garbage_bytes.load(Ordering::Relaxed) >= 19);
        assert_eq!(shared.cfg_replies.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_full_event_ring_drops_and_counts_instead_of_blocking() {
        let (mut rx, mut c, _, counters) = core();
        let status = encode_frame_vec(T_STATUS, &[3, 0]).unwrap();
        for _ in 0..RX_RING_CAPACITY + 10 {
            rx.feed(&status, 1.0);
        }
        assert_eq!(events(&mut c).len(), RX_RING_CAPACITY);
        assert_eq!(counters.events_dropped.load(Ordering::Relaxed), 10);
    }

    #[test]
    fn a_stale_partial_frame_is_dropped_on_idle() {
        let (mut rx, mut c, ..) = core();
        let frame = encode_frame_vec(T_STATUS, &[3, 0]).unwrap();
        rx.feed(&frame[..3], 1.0);
        rx.idle(1.2); // 200 ms later: the half frame is garbage now
        rx.feed(&frame, 1.2);
        assert_eq!(events(&mut c).len(), 1);
    }
}
