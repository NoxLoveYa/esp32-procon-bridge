//! ESP32 -> PC payload parsers: STATUS, STATS, PONG.

use serde::{Deserialize, Serialize};

use crate::consts::{PONG_LEN, STATS_LEN, STATUS_LEN};
use crate::error::ProtocolError;

/// STATS (0x23) payload, every field u16 LE, covering the last second.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    /// 0x30 reports accepted by the stack.
    pub accepted: u16,
    /// 0x30 reports refused or congested.
    pub refused: u16,
    /// INPUT frames received.
    pub inputs: u16,
    /// INPUT arrival -> send call of the report that carries it, average us.
    pub wait_avg_us: u16,
    pub wait_max_us: u16,
    /// Send call -> the stack's send-report event (enqueue into L2CAP, not air time), average us.
    pub enq_avg_us: u16,
    pub enq_max_us: u16,
    /// Current sniff interval in 0.625 ms slots, 0 = active mode.
    pub sniff_slots: u16,
    /// Config key 0x01.
    pub gap_ms: u16,
    /// Key 0x02.
    pub mode: u16,
    /// Key 0x03.
    pub gyro: u16,
    /// Key 0x04.
    pub allow_sniff: u16,
    /// Gap in use after congestion back-off (= `gap_ms` without back-off).
    pub eff_gap_ms: u16,
}

impl Stats {
    /// Sniff interval in ms.
    pub fn sniff_ms(&self) -> f64 {
        f64::from(self.sniff_slots) * 0.625
    }

    /// The firmware widened its gap because the stack was congested.
    pub fn backed_off(&self) -> bool {
        self.eff_gap_ms != self.gap_ms
    }

    /// The 26-byte STATS payload: 13 fields, u16 little-endian, in PROTOCOL.md order. The inverse of
    /// [`parse_stats`]. The firmware fills the fields with [`sat_u16`] from its 32-bit counters.
    pub const fn to_bytes(&self) -> [u8; STATS_LEN] {
        let fields = [
            self.accepted,
            self.refused,
            self.inputs,
            self.wait_avg_us,
            self.wait_max_us,
            self.enq_avg_us,
            self.enq_max_us,
            self.sniff_slots,
            self.gap_ms,
            self.mode,
            self.gyro,
            self.allow_sniff,
            self.eff_gap_ms,
        ];
        let mut out = [0u8; STATS_LEN];
        let mut i = 0;
        while i < fields.len() {
            let le = fields[i].to_le_bytes();
            out[i * 2] = le[0];
            out[i * 2 + 1] = le[1];
            i += 1;
        }
        out
    }
}

/// Saturate a counter to the u16 a STATS field holds (`0xFFFF` for anything larger).
pub const fn sat_u16(v: u64) -> u16 {
    if v > 0xFFFF {
        0xFFFF
    } else {
        v as u16
    }
}

/// STATUS payload -> `(state, player LED byte)`. Extra bytes are ignored.
pub fn parse_status(payload: &[u8]) -> Result<(u8, u8), ProtocolError> {
    match payload {
        [state, leds, ..] => Ok((*state, *leds)),
        _ => Err(ProtocolError::TooShort {
            what: "STATUS",
            need: STATUS_LEN,
            got: payload.len(),
        }),
    }
}

fn u16_at(p: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([p[i], p[i + 1]])
}

/// STATS payload, exactly 26 bytes (the 24-byte layout of older firmware is an error).
pub fn parse_stats(payload: &[u8]) -> Result<Stats, ProtocolError> {
    if payload.len() != STATS_LEN {
        return Err(ProtocolError::BadLength {
            what: "STATS",
            expected: STATS_LEN,
            got: payload.len(),
        });
    }
    let f = |i: usize| u16_at(payload, i * 2);
    Ok(Stats {
        accepted: f(0),
        refused: f(1),
        inputs: f(2),
        wait_avg_us: f(3),
        wait_max_us: f(4),
        enq_avg_us: f(5),
        enq_max_us: f(6),
        sniff_slots: f(7),
        gap_ms: f(8),
        mode: f(9),
        gyro: f(10),
        allow_sniff: f(11),
        eff_gap_ms: f(12),
    })
}

/// PONG payload -> `(the PING token, ESP32 esp_timer_get_time() in us as u32)`.
pub fn parse_pong(payload: &[u8]) -> Result<(u32, u32), ProtocolError> {
    if payload.len() != PONG_LEN {
        return Err(ProtocolError::BadLength {
            what: "PONG",
            expected: PONG_LEN,
            got: payload.len(),
        });
    }
    let token = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
    let us = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
    Ok((token, us))
}
