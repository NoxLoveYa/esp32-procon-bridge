//! The link and the RX thread over `FakeSerial` (no COM port is opened): a real byte stream in small pieces,
//! PING/PONG through the ping table and the real RX thread, error and close handling.
//!
//! Ports of `test_rx_thread_decodes_pong_stats_and_cfg_log_from_a_real_byte_stream` and the dispatch and
//! ping tests of `pc/tests/test_bridge.py`. The overlapped Windows code itself is tested in `link/win.rs`
//! on a named pipe, the write ring's rules in `link/slots.rs`.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bridge_core::io::{Clock, LinkShared, MonotonicClock, RxEvent};
use bridge_core::link::OpenedLink;
use bridge_core::rx::{spawn_rx, RxThread};
use bridge_core::testkit::fake_serial::FakeSerial;
use procon_protocol::{
    encode_command, encode_config, encode_frame_vec, encode_input, encode_ping, encode_ping_input,
    FrameDecoder, CMD_STATUS, T_INPUT, T_LOG, T_PING, T_PONG, T_STATS,
};
use rtrb::Consumer;

struct Rx {
    link: OpenedLink,
    shared: Arc<LinkShared>,
    thread: Option<RxThread>,
    events: Consumer<RxEvent>,
    clock: Arc<dyn Clock>,
}

fn rx(esp: FakeSerial) -> Rx {
    let clock: Arc<dyn Clock> = Arc::new(MonotonicClock::new());
    let mut link = esp.open_link();
    let shared = Arc::new(LinkShared::new(clock.now()));
    // the RX thread owns the reader; leave a dummy behind in the link
    let reader = std::mem::replace(&mut link.reader, Box::new(NoRead));
    let (thread, events) = spawn_rx(
        reader,
        Arc::clone(&shared),
        Arc::clone(&clock),
        link.closer.flag(),
    )
    .expect("spawn rx");
    Rx {
        link,
        shared,
        thread: Some(thread),
        events,
        clock,
    }
}

struct NoRead;

impl bridge_core::io::ByteReader for NoRead {
    fn read(&mut self, _buf: &mut [u8]) -> Result<usize, bridge_core::io::LinkLost> {
        Ok(0)
    }
}

fn collect(rx: &mut Rx, want: usize) -> Vec<RxEvent> {
    let start = Instant::now();
    let mut out = Vec::new();
    while out.len() < want {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "got {} of {want} events: {out:?}",
            out.len()
        );
        match rx.events.pop() {
            Ok(e) => out.push(e),
            Err(_) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    out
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
fn the_rx_thread_decodes_pong_stats_and_cfg_log_from_a_byte_stream_that_arrives_in_pieces() {
    let esp = FakeSerial::new(Arc::new(MonotonicClock::new())).chunked(7);
    let mut r = rx(esp.clone());
    r.shared.pings.insert(41, r.clock.now());
    let mut pong = 41u32.to_le_bytes().to_vec();
    pong.extend(777u32.to_le_bytes());
    let mut stream = encode_frame_vec(T_PONG, &pong).unwrap();
    let stats: Vec<u8> = [250u16, 3, 251, 310, 1200, 2100, 4100, 0, 8, 1, 2, 1, 32]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    stream.extend(encode_frame_vec(T_STATS, &stats).unwrap());
    stream.extend(encode_frame_vec(T_LOG, b"cfg 0x03=2").unwrap());
    stream.extend(b"ESP-ROM boot text\r\n");
    esp.send_raw(&stream);
    let ev = collect(&mut r, 3);
    match ev[0] {
        RxEvent::Rtt(rtt) => assert!((0.0..1.0).contains(&rtt), "{rtt}"),
        e => panic!("{e:?}"),
    }
    let RxEvent::Stats(s) = ev[1] else {
        panic!("{:?}", ev[1])
    };
    assert_eq!((s.accepted, s.refused, s.eff_gap_ms), (250, 3, 32));
    assert_eq!(log_text(&ev[2]).as_deref(), Some("cfg 0x03=2"));
    assert_eq!(r.shared.cfg_replies.load(Ordering::Relaxed), 1);
    assert!(!r.shared.has_error());
    assert_eq!(r.shared.pings.pending(), 0);
    assert!(esp.reads() >= 3, "the stream took several reads");
    r.link.closer.close();
    assert!(r.thread.take().unwrap().join());
}

#[test]
fn status_frames_update_the_shared_atomics_for_the_input_thread() {
    let esp = FakeSerial::new(Arc::new(MonotonicClock::new()));
    let mut r = rx(esp.clone());
    esp.send_rumble([0x00, 0x01, 0x40, 0x40 + 50]);
    esp.send_status(4, 0x11);
    let _ = collect(&mut r, 1);
    esp.settle_rx();
    assert_eq!(r.shared.motors(), (255, 255), "streaming keeps rumbling");
    let st = r.shared.status().unwrap();
    assert_eq!((st.state, st.leds, st.count), (4, 0x11, 1));
    esp.send_status(3, 0);
    let _ = collect(&mut r, 1);
    esp.settle_rx();
    assert_eq!(
        r.shared.motors(),
        (0, 0),
        "any other state stops the motors"
    );
    assert!(r.shared.last_rx() > 0.0);
}

#[test]
fn a_read_error_flags_the_link_and_ends_the_thread() {
    let esp = FakeSerial::new(Arc::new(MonotonicClock::new()));
    let mut r = rx(esp.clone());
    esp.send_status(3, 0);
    let _ = collect(&mut r, 1);
    assert!(!r.shared.has_error());
    esp.unplug();
    let start = Instant::now();
    while !r.thread.as_ref().unwrap().is_finished() {
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        r.shared.has_error(),
        "the input thread sees this and drops the link"
    );
    assert!(r.thread.take().unwrap().join());
}

#[test]
fn closing_the_link_ends_the_rx_thread_and_is_not_an_error() {
    let esp = FakeSerial::new(Arc::new(MonotonicClock::new()));
    let mut r = rx(esp);
    std::thread::sleep(Duration::from_millis(30));
    r.link.closer.close();
    let start = Instant::now();
    assert!(r.thread.take().unwrap().join());
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(!r.shared.has_error(), "a close is not a failure");
}

#[test]
fn ping_in_front_of_an_input_in_one_write_comes_back_as_a_round_trip() {
    let esp = FakeSerial::new(Arc::new(MonotonicClock::new()));
    let mut r = rx(esp.clone());
    // what the input thread does: stamp the token, write PING + INPUT as one buffer
    let token = 1;
    r.shared.pings.insert(token, r.clock.now());
    r.link
        .writer
        .write(&encode_ping_input(token, &[7; 45]))
        .unwrap();
    let ev = collect(&mut r, 1);
    let RxEvent::Rtt(rtt) = ev[0] else {
        panic!("{:?}", ev[0])
    };
    assert!((0.0..0.5).contains(&rtt), "{rtt}");
    // the bytes on the wire: the PING first, the INPUT right behind it
    let wire = esp.written();
    assert_eq!(wire.len(), 9 + 50);
    assert_eq!(wire[2], T_PING);
    assert_eq!(wire[9 + 2], T_INPUT);
    let mut d = FrameDecoder::new();
    let mut frames = Vec::new();
    d.feed(&wire, 0.0, |t, p| frames.push((t, p.to_vec())));
    assert_eq!(frames[0], (T_PING, 1u32.to_le_bytes().to_vec()));
    assert_eq!(frames[1], (T_INPUT, vec![7; 45]));
}

#[test]
fn a_pong_for_a_token_nobody_sent_or_sent_twice_measures_nothing() {
    let esp = FakeSerial::new(Arc::new(MonotonicClock::new()));
    let mut r = rx(esp.clone());
    // the fake answers every PING; the second answer finds the slot empty
    r.shared.pings.insert(5, r.clock.now());
    r.link.writer.write(&encode_ping(5)).unwrap();
    r.link.writer.write(&encode_ping(5)).unwrap();
    r.link.writer.write(&encode_ping(99)).unwrap(); // never stamped
    let ev = collect(&mut r, 1);
    assert!(matches!(ev[0], RxEvent::Rtt(_)));
    esp.settle_rx();
    assert!(r.events.pop().is_err(), "no more round trips");
}

#[test]
fn the_writer_records_commands_and_config_in_order() {
    let esp = FakeSerial::new(Arc::new(MonotonicClock::new()));
    let mut link = esp.open_link();
    link.writer.write(&encode_command(CMD_STATUS)).unwrap();
    link.writer.write(&encode_config(1, 8)).unwrap();
    link.writer.write(&encode_input(&[0; 45])).unwrap();
    let kinds: Vec<u8> = esp.frames().iter().map(|f| f.ftype).collect();
    assert_eq!(
        kinds,
        [
            procon_protocol::T_COMMAND,
            procon_protocol::T_CONFIG,
            T_INPUT
        ]
    );
    assert_eq!(esp.config_frames(), [(1, 8)]);
}
