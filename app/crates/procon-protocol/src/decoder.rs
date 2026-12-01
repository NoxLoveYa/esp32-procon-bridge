//! Byte-stream decoder for the ESP32 -> PC direction (the firmware side is `esp_parser`).
//!
//! Resyncs on the sync bytes, drops bad-CRC frames, keeps a lone trailing `A5` across feeds, drops a
//! partial frame that sits for 50 ms, and skips a bogus header that claims a long payload when a good
//! frame is already complete inside its span. The buffer is a fixed array: no allocation.

use crate::consts::{STALE_SECONDS, SYNC};
use crate::crc::crc8;

/// Buffer size. After every scan fewer than 260 bytes stay pending, so a feed of any length is
/// processed in chunks that always fit.
const CAP: usize = 1024;

/// Index of the first `A5 5A` in `buf`.
fn find_sync(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == SYNC)
}

/// A CRC-valid frame starts after the first byte and is complete inside `buf`.
fn valid_frame_after_first(buf: &[u8]) -> bool {
    let mut from = 1;
    while let Some(rel) = find_sync(&buf[from..]) {
        let j = from + rel;
        if buf.len() - j >= 5 {
            let end = j + 4 + usize::from(buf[j + 3]); // index of the CRC byte
            if end < buf.len() && crc8(&buf[j + 2..end]) == buf[end] {
                return true;
            }
        }
        from = j + 1;
    }
    false
}

/// Decoder for the ESP32 -> PC byte stream.
#[derive(Clone)]
pub struct FrameDecoder {
    buf: [u8; CAP],
    start: usize,
    end: usize,
    last_rx: f64,
    dropped_bytes: u64,
}

impl Default for FrameDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self {
            buf: [0; CAP],
            start: 0,
            end: 0,
            last_rx: 0.0,
            dropped_bytes: 0,
        }
    }

    /// Bytes thrown away so far (garbage, bad-CRC frames, stale partial frames).
    pub fn dropped_bytes(&self) -> u64 {
        self.dropped_bytes
    }

    /// Bytes held back waiting for the rest of a frame.
    pub fn pending(&self) -> usize {
        self.end - self.start
    }

    /// Feed `data` received at time `now` (seconds, any steady epoch). `on_frame(type, payload)` runs
    /// for every CRC-valid frame; the caller ignores types it does not know. Call with an empty
    /// `data` now and then so a bogus header that claims a long payload cannot hold back real frames.
    pub fn feed(&mut self, data: &[u8], now: f64, mut on_frame: impl FnMut(u8, &[u8])) {
        if self.pending() > 0 && data.is_empty() && now - self.last_rx > STALE_SECONDS {
            // Stale partial frame: skip its first byte and rescan what is left.
            self.skip(1);
            self.last_rx = now;
        }
        if !data.is_empty() {
            self.last_rx = now;
        }
        let mut rest = data;
        loop {
            self.compact();
            let take = rest.len().min(CAP - self.end);
            self.buf[self.end..self.end + take].copy_from_slice(&rest[..take]);
            self.end += take;
            rest = &rest[take..];
            self.scan(&mut on_frame);
            if rest.is_empty() {
                break;
            }
        }
    }

    fn skip(&mut self, n: usize) {
        self.start += n;
        self.dropped_bytes += n as u64;
    }

    fn compact(&mut self) {
        if self.start > 0 {
            self.buf.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
        }
    }

    fn scan(&mut self, on_frame: &mut impl FnMut(u8, &[u8])) {
        loop {
            let buf = &self.buf[self.start..self.end];
            let Some(i) = find_sync(buf) else {
                let keep = usize::from(buf.last() == Some(&SYNC[0]));
                let cut = buf.len() - keep;
                if cut > 0 {
                    self.skip(cut);
                }
                return;
            };
            if i > 0 {
                self.skip(i);
                continue;
            }
            if buf.len() < 4 {
                return;
            }
            let n = usize::from(buf[3]);
            let total = 5 + n;
            if buf.len() < total {
                if valid_frame_after_first(buf) {
                    // A bogus header claiming a long payload: a good frame is already complete
                    // inside its span, so skip the first byte and rescan.
                    self.skip(1);
                    continue;
                }
                return;
            }
            if crc8(&buf[2..4 + n]) == buf[4 + n] {
                on_frame(buf[2], &buf[4..4 + n]);
                self.start += total;
            } else {
                self.skip(1);
            }
        }
    }
}
