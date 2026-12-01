//! Per-second counters behind the STATS frame (PROTOCOL.md 0x23), and the queue that pairs each 0x30
//! send call with its send-complete event. Port of `firmware/src/bridge_stats.c` (docs/V2-DESIGN.md
//! F18, F40). No locking here: the caller serialises access.
//!
//! The 26-byte payload itself is packed by [`procon_protocol::Stats::to_bytes`], the one definition
//! the app parses with.

#![deny(clippy::indexing_slicing)]

use procon_protocol::{sat_u16, Stats, STATS_LEN};

use crate::time::Us32;

/// Bytes of the STATS payload.
pub const STATS_PAYLOAD_LEN: usize = STATS_LEN;

/// The counters of one second. Plain wrapping counters, as in C.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BridgeStats {
    /// 0x30 reports the stack accepted.
    pub accepted: u32,
    /// 0x30 reports refused or congested.
    pub refused: u32,
    /// INPUT frames received.
    pub inputs: u32,
    /// INPUT frames carried by a report (the wait samples).
    pub wait_n: u32,
    pub wait_sum_us: u64,
    pub wait_max_us: u32,
    /// Send-complete samples.
    pub done_n: u32,
    pub done_sum_us: u64,
    pub done_max_us: u32,
}

/// Values of the current configuration and link, filled in by the caller at pack time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatsContext {
    /// Slots of 0.625 ms, 0 = active mode.
    pub sniff_interval: u16,
    pub min_gap_ms: u16,
    pub send_mode: u16,
    pub gyro_mode: u16,
    pub allow_sniff: u16,
    /// Gap in use after congestion back-off (= `min_gap_ms` without back-off).
    pub effective_gap_ms: u16,
}

impl BridgeStats {
    pub const fn new() -> Self {
        Self {
            accepted: 0,
            refused: 0,
            inputs: 0,
            wait_n: 0,
            wait_sum_us: 0,
            wait_max_us: 0,
            done_n: 0,
            done_sum_us: 0,
            done_max_us: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn on_input(&mut self) {
        self.inputs = self.inputs.wrapping_add(1);
    }

    pub fn on_accepted(&mut self) {
        self.accepted = self.accepted.wrapping_add(1);
    }

    pub fn on_refused(&mut self) {
        self.refused = self.refused.wrapping_add(1);
    }

    /// An INPUT frame waited this long (arrival to the send call of the report that carries it).
    pub fn on_wait(&mut self, us: u32) {
        self.wait_n = self.wait_n.wrapping_add(1);
        self.wait_sum_us = self.wait_sum_us.wrapping_add(u64::from(us));
        if us > self.wait_max_us {
            self.wait_max_us = us;
        }
    }

    /// A send took this long (send call to send-complete event).
    pub fn on_done(&mut self, us: u32) {
        self.done_n = self.done_n.wrapping_add(1);
        self.done_sum_us = self.done_sum_us.wrapping_add(u64::from(us));
        if us > self.done_max_us {
            self.done_max_us = us;
        }
    }

    /// The STATS fields: each saturated at 65535, averages rounded down and 0 without samples.
    /// Does not reset `self`.
    pub fn to_stats(&self, ctx: &StatsContext) -> Stats {
        let avg = |sum: u64, n: u32| if n == 0 { 0 } else { sum / u64::from(n) };
        Stats {
            accepted: sat_u16(u64::from(self.accepted)),
            refused: sat_u16(u64::from(self.refused)),
            inputs: sat_u16(u64::from(self.inputs)),
            wait_avg_us: sat_u16(avg(self.wait_sum_us, self.wait_n)),
            wait_max_us: sat_u16(u64::from(self.wait_max_us)),
            enq_avg_us: sat_u16(avg(self.done_sum_us, self.done_n)),
            enq_max_us: sat_u16(u64::from(self.done_max_us)),
            sniff_slots: ctx.sniff_interval,
            gap_ms: ctx.min_gap_ms,
            mode: ctx.send_mode,
            gyro: ctx.gyro_mode,
            allow_sniff: ctx.allow_sniff,
            eff_gap_ms: ctx.effective_gap_ms,
        }
    }

    /// The 26-byte STATS payload (13 x u16 LE, each saturated at 65535). Does not reset `self`.
    pub fn pack(&self, ctx: &StatsContext) -> [u8; STATS_PAYLOAD_LEN] {
        self.to_stats(ctx).to_bytes()
    }
}

/// Capacity of [`TxQueue`].
pub const TXQ_CAP: usize = 16;

/// Send-call timestamps, oldest first, paired with the send-complete events in order. The pairing is
/// by order only (the stack gives no call id), so it is approximate: if an event is ever lost or
/// extra, later timings are matched to the wrong call until the queue is reset at the next
/// connection. Whether an event is a 0x30 report is NOT taken from the queue; the caller reads it
/// from the event's report id and uses the queued flag only to discard an obviously mismatched
/// timing sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxQueue {
    t_us: [Us32; TXQ_CAP],
    /// A 0x30 report (counted in STATS), not a 0x21 subcommand reply.
    is_stream: [bool; TXQ_CAP],
    /// Index of the oldest entry.
    head: u8,
    count: u8,
}

impl Default for TxQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl TxQueue {
    pub const fn new() -> Self {
        Self {
            t_us: [Us32::ZERO; TXQ_CAP],
            is_stream: [false; TXQ_CAP],
            head: 0,
            count: 0,
        }
    }

    pub fn reset(&mut self) {
        self.head = 0;
        self.count = 0;
    }

    /// Entries held.
    pub const fn len(&self) -> usize {
        self.count as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Remember a send call made at `t`. When full the oldest entry is dropped.
    pub fn push(&mut self, t: Us32, is_stream: bool) {
        if usize::from(self.count) == TXQ_CAP {
            self.head = ((usize::from(self.head) + 1) % TXQ_CAP) as u8;
            self.count -= 1;
        }
        let slot = (usize::from(self.head) + usize::from(self.count)) % TXQ_CAP;
        if let (Some(t_slot), Some(s_slot)) =
            (self.t_us.get_mut(slot), self.is_stream.get_mut(slot))
        {
            *t_slot = t;
            *s_slot = is_stream;
        }
        self.count += 1;
    }

    /// Take the oldest entry. `None` when empty.
    pub fn pop(&mut self) -> Option<(Us32, bool)> {
        if self.count == 0 {
            return None;
        }
        let head = usize::from(self.head);
        let entry = (*self.t_us.get(head)?, *self.is_stream.get(head)?);
        self.head = ((head + 1) % TXQ_CAP) as u8;
        self.count -= 1;
        Some(entry)
    }

    /// Take back the newest entry (its send call failed, so no event will follow). `false` when
    /// empty.
    pub fn unpush(&mut self) -> bool {
        if self.count == 0 {
            return false;
        }
        self.count -= 1;
        true
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    //! The 13 cases of `firmware/test/test_stats/test_stats.c`, same names without the `test_`
    //! prefix, same inputs, same asserted values. The three that went through `frame_parser` use
    //! `procon_protocol::{encode_frame, EspParser}`.

    use std::vec::Vec;

    use procon_protocol::{
        encode_frame, EspParser, CFG_GAP, MAX_FRAME_LEN, PING_LEN, PONG_LEN, STATS_LEN, T_CONFIG,
        T_PING, T_PONG, T_STATS,
    };

    use super::*;

    fn ctx() -> StatsContext {
        StatsContext {
            sniff_interval: 0,
            min_gap_ms: 8,
            send_mode: 1,
            gyro_mode: 2,
            allow_sniff: 1,
            effective_gap_ms: 8,
        }
    }

    fn field(out: &[u8; STATS_PAYLOAD_LEN], i: usize) -> u16 {
        u16::from(out[i * 2]) | (u16::from(out[i * 2 + 1]) << 8)
    }

    #[test]
    fn payload_length_matches_protocol() {
        assert_eq!(STATS_LEN, STATS_PAYLOAD_LEN);
        assert_eq!(26, STATS_PAYLOAD_LEN);
    }

    #[test]
    fn empty_second_packs_zero_counters_and_the_context() {
        let s = BridgeStats::new();
        let out = s.pack(&ctx());
        for i in 0..7 {
            assert_eq!(field(&out, i), 0); // counters, waits, send-complete: no division by zero
        }
        assert_eq!(field(&out, 7), 0); // sniff interval: active mode
        assert_eq!(field(&out, 8), 8); // min gap
        assert_eq!(field(&out, 9), 1); // send mode
        assert_eq!(field(&out, 10), 2); // gyro scaling
        assert_eq!(field(&out, 11), 1); // allow sniff
        assert_eq!(field(&out, 12), 8); // effective gap: no back-off, equals the min gap
    }

    #[test]
    fn every_field_lands_at_its_offset_little_endian() {
        let mut s = BridgeStats::new();
        for _ in 0..125 {
            s.on_accepted();
        }
        for _ in 0..3 {
            s.on_refused();
        }
        for _ in 0..250 {
            s.on_input();
        }
        s.on_wait(2000);
        s.on_wait(4000);
        s.on_wait(600); // avg 2200, max 4000
        s.on_done(1000);
        s.on_done(3000); // avg 2000, max 3000
        let c = StatsContext {
            sniff_interval: 0x0123,
            min_gap_ms: 0x0C,
            send_mode: 0,
            gyro_mode: 1,
            allow_sniff: 0,
            effective_gap_ms: 0x0140, // 320: both bytes of the new field are used
        };
        let out = s.pack(&c);

        assert_eq!(out[0], 125); // offset 0: accepted
        assert_eq!(out[1], 0);
        assert_eq!(field(&out, 0), 125);
        assert_eq!(field(&out, 1), 3); // offset 2: refused
        assert_eq!(field(&out, 2), 250); // offset 4: INPUT frames
        assert_eq!(field(&out, 3), 2200); // offset 6: average wait
        assert_eq!(field(&out, 4), 4000); // offset 8: max wait
        assert_eq!(field(&out, 5), 2000); // offset 10: average send-complete
        assert_eq!(field(&out, 6), 3000); // offset 12: max send-complete
        assert_eq!(out[14], 0x23); // offset 14: sniff interval, low byte first
        assert_eq!(out[15], 0x01);
        assert_eq!(field(&out, 8), 0x0C); // offset 16: min gap
        assert_eq!(field(&out, 9), 0); // offset 18: send mode
        assert_eq!(field(&out, 10), 1); // offset 20: gyro scaling
        assert_eq!(field(&out, 11), 0); // offset 22: allow sniff
        assert_eq!(out[24], 0x40); // offset 24: effective gap, low byte first
        assert_eq!(out[25], 0x01);
        assert_eq!(field(&out, 12), 0x0140);
    }

    #[test]
    fn average_rounds_down_and_uses_64_bit_sums() {
        // 7 + 8 = 15 / 2 = 7
        let mut s = BridgeStats::new();
        s.on_wait(7);
        s.on_wait(8);
        assert_eq!(field(&s.pack(&ctx()), 3), 7);

        // sums beyond 32 bits: 3 samples of 3 s each
        s.reset();
        for _ in 0..3 {
            s.on_done(3_000_000);
        }
        s.done_sum_us += 4_000_000_000; // push the sum above 2^32
        s.done_n += 1; // 4 samples: (9e6 + 4e9) / 4 = 1002250000 -> saturates at 65535
        assert_eq!(field(&s.pack(&ctx()), 5), 0xFFFF);
    }

    #[test]
    fn fields_saturate_at_u16() {
        let mut s = BridgeStats::new();
        s.accepted = 70000;
        s.refused = 65536;
        s.inputs = 65535;
        s.on_wait(5_000_000);
        s.on_done(70000);
        let out = s.pack(&ctx());
        assert_eq!(field(&out, 0), 0xFFFF);
        assert_eq!(field(&out, 1), 0xFFFF);
        assert_eq!(field(&out, 2), 65535);
        assert_eq!(field(&out, 3), 0xFFFF);
        assert_eq!(field(&out, 4), 0xFFFF);
        assert_eq!(field(&out, 5), 0xFFFF);
        assert_eq!(field(&out, 6), 0xFFFF);
    }

    #[test]
    fn max_keeps_the_largest_and_pack_does_not_reset() {
        let mut s = BridgeStats::new();
        s.on_wait(100);
        s.on_wait(900);
        s.on_wait(300);
        let out = s.pack(&ctx());
        assert_eq!(field(&out, 4), 900);
        let out = s.pack(&ctx()); // the caller resets: packing twice gives the same
        assert_eq!(field(&out, 4), 900);
        assert_eq!(field(&out, 3), 433); // 1300 / 3
        s.reset();
        let out = s.pack(&ctx());
        assert_eq!(field(&out, 3), 0);
        assert_eq!(field(&out, 4), 0);
    }

    // ---- send-call queue: send-complete events come back in call order ----

    fn t(x: u32) -> Us32 {
        Us32::new(x)
    }

    #[test]
    fn txq_pairs_events_with_calls_in_order() {
        let mut q = TxQueue::new();
        assert_eq!(q.pop(), None);
        q.push(t(1000), true);
        q.push(t(9000), false); // a 0x21 subcommand reply in between
        q.push(t(17000), true);
        assert_eq!(q.pop(), Some((t(1000), true)));
        assert_eq!(q.pop(), Some((t(9000), false)));
        assert_eq!(q.pop(), Some((t(17000), true)));
        assert_eq!(q.pop(), None);
    }

    #[test]
    fn txq_unpush_takes_back_the_newest_only() {
        let mut q = TxQueue::new();
        q.push(t(1), true);
        q.push(t(2), true);
        assert!(q.unpush()); // the call that failed
        assert_eq!(q.pop(), Some((t(1), true)));
        assert_eq!(q.pop(), None);
        assert!(!q.unpush());
    }

    #[test]
    fn txq_full_drops_the_oldest() {
        let mut q = TxQueue::new();
        for i in 1..=(TXQ_CAP as u32 + 3) {
            q.push(t(i), true);
        }
        assert_eq!(q.len(), TXQ_CAP);
        assert_eq!(q.pop().map(|e| e.0), Some(t(4))); // 1..3 were dropped
        for i in 5..=(TXQ_CAP as u32 + 3) {
            assert_eq!(q.pop().map(|e| e.0), Some(t(i)));
        }
        assert_eq!(q.pop(), None);
        assert!(q.is_empty());
    }

    #[test]
    fn txq_wraps_around_the_ring() {
        let mut q = TxQueue::new();
        for i in 0..100u32 {
            // push/pop through the ring several times
            q.push(t(i), (i & 1) != 0);
            assert_eq!(q.pop(), Some((t(i), (i & 1) != 0)));
        }
    }

    // ---- the frame carrying it ----

    #[test]
    fn stats_frame_encoding() {
        let s = BridgeStats::new();
        let out = s.pack(&ctx());
        let mut f = [0u8; MAX_FRAME_LEN];
        let n = encode_frame(T_STATS, &out, &mut f).unwrap();
        assert_eq!(n, 4 + 26 + 1);
        assert_eq!(f[0], 0xA5);
        assert_eq!(f[1], 0x5A);
        assert_eq!(f[2], 0x23);
        assert_eq!(f[3], 26);
        assert_eq!(f[4..30], out);
    }

    // ---- PING / CONFIG frames reach the callback (the firmware's side of PROTOCOL.md) ----

    fn feed(p: &mut EspParser, data: &[u8], frames: &mut Vec<(u8, usize)>) {
        p.feed(data, 0, |ty, payload| frames.push((ty, payload.len())));
    }

    #[test]
    fn parser_accepts_ping_and_config_with_exact_lengths() {
        let mut p = EspParser::new();
        let mut frames = Vec::new();
        let mut f = [0u8; MAX_FRAME_LEN];
        let token = [1u8, 2, 3, 4];
        let n = encode_frame(T_PING, &token, &mut f).unwrap();
        feed(&mut p, &f[..n], &mut frames);
        assert_eq!(frames, [(T_PING, 4)]);

        let cfg = [CFG_GAP, 12, 0];
        let n = encode_frame(T_CONFIG, &cfg, &mut f).unwrap();
        feed(&mut p, &f[..n], &mut frames);
        assert_eq!(frames, [(T_PING, 4), (T_CONFIG, 3)]);

        // wrong lengths are dropped
        let n = encode_frame(T_PING, &token[..3], &mut f).unwrap();
        feed(&mut p, &f[..n], &mut frames);
        let n = encode_frame(T_CONFIG, &cfg[..2], &mut f).unwrap();
        feed(&mut p, &f[..n], &mut frames);
        assert_eq!(frames.len(), 2);
        assert_eq!(PING_LEN, 4);
    }

    #[test]
    fn parser_still_rejects_esp_to_pc_types() {
        let mut p = EspParser::new();
        let mut frames = Vec::new();
        let mut f = [0u8; MAX_FRAME_LEN];
        let pong = [0u8; PONG_LEN];
        let n = encode_frame(T_PONG, &pong, &mut f).unwrap();
        feed(&mut p, &f[..n], &mut frames);
        let stats = [0u8; STATS_LEN];
        let n = encode_frame(T_STATS, &stats, &mut f).unwrap();
        feed(&mut p, &f[..n], &mut frames);
        assert_eq!(frames.len(), 0);
    }

    // ---- new in the port ----

    #[test]
    fn the_counters_wrap_like_c_unsigned() {
        let mut s = BridgeStats::new();
        s.accepted = u32::MAX;
        s.on_accepted();
        assert_eq!(s.accepted, 0);
        s.wait_n = u32::MAX;
        s.wait_sum_us = u64::MAX;
        s.on_wait(1);
        assert_eq!((s.wait_n, s.wait_sum_us), (0, 0));
    }

    #[test]
    fn the_pack_parses_back_as_the_stats_struct() {
        let mut s = BridgeStats::new();
        s.on_accepted();
        s.on_wait(300);
        s.on_done(120);
        let c = ctx();
        let st = s.to_stats(&c);
        assert_eq!(procon_protocol::parse_stats(&s.pack(&c)).unwrap(), st);
        assert_eq!((st.accepted, st.wait_avg_us, st.enq_avg_us), (1, 300, 120));
        assert_eq!((st.gap_ms, st.eff_gap_ms, st.sniff_slots), (8, 8, 0));
    }
}
