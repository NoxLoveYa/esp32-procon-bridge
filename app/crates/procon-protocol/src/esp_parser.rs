//! Resynchronising frame parser for the PC -> ESP32 direction: the firmware side of the link.
//! Port of `firmware/src/frame_parser.c` (the C file stays until the C firmware is removed); the
//! behaviour is the same, byte for byte, and the 18 Unity cases of `test_frame_parser.c` are ported
//! as `esp_parser::tests`. The ESP32 -> PC direction is [`crate::FrameDecoder`].
//!
//! The parser holds every byte since the last sync candidate. When a candidate turns out bad
//! (unknown type, wrong length for a known type, bad CRC) it drops only the first byte and
//! re-examines the rest, so a real frame hidden behind a false `A5 5A` inside garbage is still
//! found. It accepts only the four PC -> ESP32 types, each with its fixed payload length.
//!
//! No allocation, no panic path (`indexing_slicing` is denied), time is a wrapping `u32` in
//! milliseconds from any monotonic clock.

#![deny(clippy::indexing_slicing)]

use crate::consts::*;
use crate::crc::crc8;

/// Largest frame the parser can hold (the same buffer size as the C parser).
const CAP: usize = MAX_FRAME_LEN;
/// `A5 5A type len`.
const HEADER_LEN: usize = 4;

/// Payload length of a type the ESP32 accepts, `None` for any other type (ESP32 -> PC types
/// included).
pub const fn expected_len(ftype: u8) -> Option<usize> {
    match ftype {
        T_INPUT => Some(INPUT_LEN),
        T_COMMAND => Some(COMMAND_LEN),
        T_PING => Some(PING_LEN),
        T_CONFIG => Some(CONFIG_LEN),
        _ => None,
    }
}

/// Counters of the parser (C `frame_stats_t`). Plain `u32`, wrapping.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ParserStats {
    /// Frames delivered.
    pub good: u32,
    /// Sync, known type, right length, CRC mismatch (counts one dropped byte each).
    pub bad_crc: u32,
    /// Sync, but an unknown type or a wrong length for the type (one dropped byte each).
    pub bad_header: u32,
    /// Bytes skipped outside any frame candidate.
    pub garbage: u32,
    /// Partial frames dropped by [`EspParser::tick`].
    pub stalled: u32,
}

enum Eval {
    NeedMore,
    /// A complete CRC-valid frame with this payload length.
    Good(usize),
    Garbage,
    BadHeader,
    BadCrc,
}

/// Parser for the PC -> ESP32 byte stream.
#[derive(Clone)]
pub struct EspParser {
    buf: [u8; CAP],
    n: usize,
    last_byte_ms: u32,
    stats: ParserStats,
}

impl Default for EspParser {
    fn default() -> Self {
        Self::new()
    }
}

impl EspParser {
    pub const fn new() -> Self {
        Self {
            buf: [0; CAP],
            n: 0,
            last_byte_ms: 0,
            stats: ParserStats {
                good: 0,
                bad_crc: 0,
                bad_header: 0,
                garbage: 0,
                stalled: 0,
            },
        }
    }

    /// Counters since `new`.
    pub const fn stats(&self) -> ParserStats {
        self.stats
    }

    /// Bytes held back, waiting for the rest of a frame.
    pub const fn pending(&self) -> usize {
        self.n
    }

    /// Feed received bytes. `now_ms` is any monotonic millisecond clock (wrapping `u32`).
    /// `on_frame(type, payload)` runs for every CRC-valid frame, in order, before the next byte is
    /// taken in.
    pub fn feed(&mut self, data: &[u8], now_ms: u32, mut on_frame: impl FnMut(u8, &[u8])) {
        for &byte in data {
            if let Some(slot) = self.buf.get_mut(self.n) {
                *slot = byte;
                self.n += 1;
            }
            self.last_byte_ms = now_ms;
            self.settle(&mut on_frame);
        }
    }

    /// Call periodically (the firmware does it once per RX loop). Drops a partial frame that has
    /// stalled for more than [`STALL_MS`].
    pub fn tick(&mut self, now_ms: u32) {
        if self.n > 0 && now_ms.wrapping_sub(self.last_byte_ms) > STALL_MS {
            self.stats.stalled = self.stats.stalled.wrapping_add(1);
            self.n = 0;
        }
    }

    fn evaluate(&self) -> Eval {
        let n = self.n;
        let at = |i: usize| self.buf.get(i).copied().unwrap_or(0);
        if n >= 1 && at(0) != SYNC[0] {
            return Eval::Garbage;
        }
        if n >= 2 && at(1) != SYNC[1] {
            // A5 followed by something else: only the first byte is garbage.
            return Eval::Garbage;
        }
        let want = if n >= 3 { expected_len(at(2)) } else { None };
        if n >= 3 && want.is_none() {
            return Eval::BadHeader;
        }
        if n >= HEADER_LEN && Some(usize::from(at(3))) != want {
            return Eval::BadHeader;
        }
        if n < HEADER_LEN {
            return Eval::NeedMore;
        }
        let len = usize::from(at(3));
        let total = HEADER_LEN + len + 1;
        if n < total {
            return Eval::NeedMore;
        }
        match self.buf.get(2..HEADER_LEN + len) {
            Some(covered) if crc8(covered) == at(HEADER_LEN + len) => Eval::Good(len),
            _ => Eval::BadCrc,
        }
    }

    /// Drop the first `count` bytes and keep the rest.
    fn drop_front(&mut self, count: usize) {
        let count = count.min(self.n);
        self.buf.copy_within(count..self.n, 0);
        self.n -= count;
    }

    fn settle(&mut self, on_frame: &mut impl FnMut(u8, &[u8])) {
        while self.n > 0 {
            match self.evaluate() {
                Eval::NeedMore => return,
                Eval::Good(len) => {
                    // After a resync the buffer can hold more than this frame: keep what follows.
                    self.stats.good = self.stats.good.wrapping_add(1);
                    if let (Some(&ftype), Some(payload)) =
                        (self.buf.get(2), self.buf.get(HEADER_LEN..HEADER_LEN + len))
                    {
                        on_frame(ftype, payload);
                    }
                    self.drop_front(HEADER_LEN + len + 1);
                }
                Eval::Garbage => {
                    self.stats.garbage = self.stats.garbage.wrapping_add(1);
                    self.drop_front(1);
                }
                Eval::BadHeader => {
                    self.stats.bad_header = self.stats.bad_header.wrapping_add(1);
                    self.drop_front(1);
                }
                Eval::BadCrc => {
                    self.stats.bad_crc = self.stats.bad_crc.wrapping_add(1);
                    self.drop_front(1);
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    //! The 18 cases of `firmware/test/test_frame_parser/test_frame_parser.c`, same names without the
    //! `test_` prefix, same inputs, same asserted values.

    use std::vec::Vec;

    use super::*;
    use crate::frame::encode_frame;

    #[derive(Default)]
    struct Sink {
        frames: Vec<(u8, Vec<u8>)>,
    }

    struct Rig {
        parser: EspParser,
        sink: Sink,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                parser: EspParser::new(),
                sink: Sink::default(),
            }
        }

        fn feed_at(&mut self, data: &[u8], now_ms: u32) {
            let Rig { parser, sink } = self;
            parser.feed(data, now_ms, |t, p| sink.frames.push((t, p.to_vec())));
        }

        fn feed(&mut self, data: &[u8]) {
            self.feed_at(data, 0);
        }

        fn count(&self) -> usize {
            self.sink.frames.len()
        }
    }

    fn frame(ftype: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = [0u8; MAX_FRAME_LEN];
        let n = encode_frame(ftype, payload, &mut out).unwrap();
        out[..n].to_vec()
    }

    fn make_input(seed: u8) -> Vec<u8> {
        let payload: Vec<u8> = (0..INPUT_LEN)
            .map(|i| seed.wrapping_add((i * 7) as u8))
            .collect();
        frame(T_INPUT, &payload)
    }

    fn make_command(cmd: u8) -> Vec<u8> {
        frame(T_COMMAND, &[cmd])
    }

    #[test]
    fn crc8_check_value() {
        // CRC-8 (poly 0x07, init 0, no reflection, no xorout) of "123456789" is 0xF4.
        assert_eq!(crc8(b"123456789"), 0xF4);
        assert_eq!(crc8(b""), 0x00);
    }

    #[test]
    fn encode_layout() {
        let f = frame(0x21, &[0xAB, 0xCD]);
        assert_eq!(f.len(), 7);
        assert_eq!(f[..4], [0xA5, 0x5A, 0x21, 0x02]);
        assert_eq!(f[6], crc8(&f[2..6])); // type, len, payload
    }

    #[test]
    fn valid_input_frame() {
        let mut r = Rig::new();
        let f = make_input(1);
        assert_eq!(f.len(), 50);
        r.feed(&f);
        assert_eq!(r.count(), 1);
        let (t, p) = &r.sink.frames[0];
        assert_eq!(*t, T_INPUT);
        assert_eq!(p.len(), INPUT_LEN);
        assert_eq!(p[0], 1);
        assert_eq!(p[44], 1u8.wrapping_add((44 * 7) as u8));
    }

    #[test]
    fn command_frame() {
        let mut r = Rig::new();
        r.feed(&make_command(CMD_PAIR));
        assert_eq!(r.count(), 1);
        assert_eq!(r.sink.frames[0], (T_COMMAND, std::vec![CMD_PAIR]));
    }

    #[test]
    fn byte_at_a_time() {
        let mut r = Rig::new();
        for b in make_input(9) {
            r.feed(&[b]);
        }
        assert_eq!(r.count(), 1);
    }

    #[test]
    fn back_to_back_frames() {
        let mut r = Rig::new();
        let mut f = make_input(1);
        f.extend(make_command(CMD_STATUS));
        f.extend(make_input(2));
        r.feed(&f);
        assert_eq!(r.count(), 3);
        assert_eq!(r.sink.frames[1].0, T_COMMAND);
    }

    #[test]
    fn boot_rom_text_before_frame() {
        let rom = b"ets Jun  8 2016 00:22:57\r\n\r\nrst:0x1 (POWERON_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)\r\n";
        let mut r = Rig::new();
        r.feed(rom);
        r.feed(&make_input(3));
        assert_eq!(r.count(), 1);
        assert_eq!(r.parser.stats().garbage as usize, rom.len());
    }

    #[test]
    fn garbage_between_frames() {
        let junk = [0x00, 0xFF, 0xA5, 0xA5, 0x5A, 0x5A, 0x33, 0xA5];
        let mut r = Rig::new();
        r.feed(&make_input(4));
        r.feed(&junk);
        r.feed(&make_input(5));
        assert_eq!(r.count(), 2);
        assert_eq!(r.sink.frames[1].1[0], 5);
    }

    #[test]
    fn bad_crc_dropped_then_recovers() {
        let mut r = Rig::new();
        let mut f = make_input(6);
        *f.last_mut().unwrap() ^= 0x01;
        r.feed(&f);
        assert_eq!(r.count(), 0);
        assert_eq!(r.parser.stats().bad_crc, 1);
        r.feed(&make_input(7));
        assert_eq!(r.count(), 1);
        assert_eq!(r.sink.frames[0].1[0], 7);
    }

    #[test]
    fn corrupt_payload_byte_dropped() {
        let mut r = Rig::new();
        let mut f = make_input(6);
        f[10] ^= 0x40;
        r.feed(&f);
        assert_eq!(r.count(), 0);
    }

    #[test]
    fn real_frame_hidden_inside_false_sync() {
        // An INPUT header whose payload never comes (a lost frame), followed by real frames. The
        // false candidate swallows 46 bytes of them and fails its CRC; every real frame must still
        // arrive.
        let mut buf = std::vec![SYNC[0], SYNC[1], T_INPUT, INPUT_LEN as u8];
        for i in 0..8u8 {
            buf.extend(make_command(0x10 + i));
        }
        let mut r = Rig::new();
        r.feed(&buf);
        assert_eq!(r.count(), 8);
        for i in 0..8u8 {
            assert_eq!(r.sink.frames[usize::from(i)].1[0], 0x10 + i);
        }
    }

    #[test]
    fn false_sync_with_short_candidate() {
        // A5 5A 11 01 [A5] [5A] ...: a command candidate whose "payload" and "crc" eat the next sync.
        let mut buf = std::vec![SYNC[0], SYNC[1], T_COMMAND, COMMAND_LEN as u8];
        buf.extend(make_command(CMD_PAIR));
        let mut r = Rig::new();
        r.feed(&buf);
        assert_eq!(r.count(), 1);
        assert_eq!(r.sink.frames[0].1[0], CMD_PAIR);
    }

    #[test]
    fn unknown_type_dropped() {
        let mut r = Rig::new();
        r.feed(&frame(0x30, &[1, 2]));
        assert_eq!(r.count(), 0);
        assert!(r.parser.stats().bad_header >= 1);
        r.feed(&make_command(CMD_STATUS));
        assert_eq!(r.count(), 1);
    }

    #[test]
    fn esp_to_pc_types_are_not_accepted() {
        let mut r = Rig::new();
        r.feed(&frame(T_RUMBLE, &[0; RUMBLE_LEN]));
        assert_eq!(r.count(), 0);
        // INFO is ESP32 -> PC too.
        r.feed(&frame(T_INFO, &[0; 20]));
        assert_eq!(r.count(), 0);
    }

    #[test]
    fn wrong_length_for_type_dropped() {
        let mut r = Rig::new();
        r.feed(&frame(T_INPUT, &[0; 10]));
        assert_eq!(r.count(), 0);
        r.feed(&make_input(8));
        assert_eq!(r.count(), 1);
    }

    #[test]
    fn stalled_partial_frame_is_discarded() {
        let mut r = Rig::new();
        let f = make_input(1);
        r.feed_at(&f[..20], 1000); // the first 20 bytes only
        r.parser.tick(1000 + STALL_MS + 1);
        assert_eq!(r.parser.stats().stalled, 1);
        assert_eq!(r.parser.pending(), 0);
        // A fresh whole frame now parses; without the discard the old prefix would corrupt it.
        r.feed_at(&f, 2000);
        assert_eq!(r.count(), 1);
    }

    #[test]
    fn tick_does_not_touch_idle_or_fresh_parser() {
        let mut r = Rig::new();
        r.parser.tick(100_000);
        assert_eq!(r.parser.stats().stalled, 0);
        r.feed_at(&[], 0);
        let f = make_input(1);
        r.feed_at(&f[..10], 5000);
        r.parser.tick(5010);
        assert_eq!(r.parser.stats().stalled, 0);
        r.feed_at(&f[10..], 5011);
        assert_eq!(r.count(), 1);
    }

    #[test]
    fn fuzz_frames_survive_random_garbage() {
        // Same generator and seed as the Unity test.
        let mut state: u32 = 12345;
        let mut rng = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        let mut r = Rig::new();
        let mut sent = 0;
        for round in 0..500u32 {
            let jn = usize::from(rng()) % 40;
            let junk: Vec<u8> = (0..jn).map(|_| rng()).collect();
            r.feed(&junk);
            r.feed(&make_input(round as u8));
            sent += 1;
            // Re-feed a cleanly delimited frame so a collision with the junk cannot hide it.
            r.feed(&make_command(CMD_STATUS));
            sent += 1;
        }
        // Fixed seed. A junk-made false candidate is resolved by the resync replay, so none may be lost.
        assert_eq!(r.count(), sent);
    }
}
