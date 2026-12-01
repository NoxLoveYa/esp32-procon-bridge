//! The write ring of the Windows link (design section 4.5), separated from the Win32 calls so its rules
//! run against a fake backend on any OS.
//!
//! 16 slots. A write goes into the next slot: if that slot's earlier write is still in flight it is
//! reaped first; the frame is copied into the slot (the buffer must outlive a pending overlapped write,
//! Python kept 16 frames referenced for the same reason) and submitted. Nothing here ever waits.
//!
//! Accounting (Python `WRITE FAILS`): a completion that wrote fewer bytes than asked, or none, counts as
//! a bad write. A slot still pending when its turn comes round again (16 writes later, about 64 ms at
//! 250 Hz) means the driver is stuck: the new frame is dropped and counted, and after
//! [`STUCK_LIMIT`] such drops in a row the link is declared lost.

use std::sync::Arc;

use super::LinkCounters;
use crate::io::{FrameWriter, LinkLost};

/// Write slots.
pub const SLOTS: usize = 16;
/// Largest frame a slot holds (PING + INPUT is 59 bytes).
pub const SLOT_BYTES: usize = 64;
/// Consecutive slots found still pending before the link is declared lost.
pub const STUCK_LIMIT: u32 = 64;

/// How a started write stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Poll {
    /// The driver has not finished with the buffer yet.
    Pending,
    /// Finished; this many bytes were written.
    Done(usize),
}

/// The slot storage: buffers, `OVERLAPPED` structures and events on Windows, a fake in tests. Every
/// method must return at once.
pub trait SlotBackend: Send {
    /// Copy `data` (at most [`SLOT_BYTES`]) into slot `slot` and start writing it. An `Err` is fatal
    /// (device removed).
    fn start(&mut self, slot: usize, data: &[u8]) -> Result<Poll, LinkLost>;
    /// Check the write started in `slot`. Only called for a slot whose `start` returned `Pending`.
    fn poll(&mut self, slot: usize) -> Result<Poll, LinkLost>;
}

/// The ring: a [`FrameWriter`] over a [`SlotBackend`].
pub struct SlotRing<B: SlotBackend> {
    backend: B,
    /// Bytes expected from the write in flight in each slot.
    in_flight: [Option<usize>; SLOTS],
    next: usize,
    stuck: u32,
    counters: Arc<LinkCounters>,
}

impl<B: SlotBackend> SlotRing<B> {
    pub fn new(backend: B, counters: Arc<LinkCounters>) -> Self {
        SlotRing {
            backend,
            in_flight: [None; SLOTS],
            next: 0,
            stuck: 0,
            counters,
        }
    }

    /// Writes currently in flight.
    pub fn in_flight(&self) -> usize {
        self.in_flight.iter().flatten().count()
    }

    pub fn counters(&self) -> &Arc<LinkCounters> {
        &self.counters
    }
}

impl<B: SlotBackend> FrameWriter for SlotRing<B> {
    fn write(&mut self, bytes: &[u8]) -> Result<(), LinkLost> {
        if bytes.len() > SLOT_BYTES {
            return Err(LinkLost(format!(
                "frame of {} bytes does not fit a write slot",
                bytes.len()
            )));
        }
        let i = self.next;
        self.next = (i + 1) % SLOTS;
        if let Some(expected) = self.in_flight[i] {
            match self.backend.poll(i)? {
                Poll::Pending => {
                    self.counters.count_bad_write();
                    self.counters.count_stuck_write();
                    self.stuck += 1;
                    if self.stuck >= STUCK_LIMIT {
                        return Err(LinkLost(format!(
                            "the serial driver completed none of the last {STUCK_LIMIT} writes"
                        )));
                    }
                    return Ok(());
                }
                Poll::Done(n) => {
                    self.in_flight[i] = None;
                    if n != expected {
                        self.counters.count_bad_write();
                    }
                }
            }
        }
        match self.backend.start(i, bytes)? {
            Poll::Pending => self.in_flight[i] = Some(bytes.len()),
            Poll::Done(n) => {
                if n != bytes.len() {
                    self.counters.count_bad_write();
                }
            }
        }
        self.stuck = 0;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A driver that finishes writes when the test says so.
    #[derive(Default)]
    pub(crate) struct FakeBackend {
        /// What each slot holds while a write is in flight.
        pub busy: [Option<Vec<u8>>; SLOTS],
        /// Result handed back by `start`: `None` = pending.
        pub start_result: VecDeque<Option<usize>>,
        /// Slots whose write the driver finished, with the byte count it reports.
        pub completed: [Option<usize>; SLOTS],
        pub fail_start: Option<String>,
        pub fail_poll: Option<String>,
        pub started: Vec<(usize, Vec<u8>)>,
    }

    impl SlotBackend for FakeBackend {
        fn start(&mut self, slot: usize, data: &[u8]) -> Result<Poll, LinkLost> {
            assert!(
                self.busy[slot].is_none(),
                "slot {slot} reused while its write was still in flight"
            );
            if let Some(e) = &self.fail_start {
                return Err(LinkLost(e.clone()));
            }
            self.started.push((slot, data.to_vec()));
            match self.start_result.pop_front().flatten() {
                Some(n) => Ok(Poll::Done(n)),
                None => {
                    self.busy[slot] = Some(data.to_vec());
                    Ok(Poll::Pending)
                }
            }
        }

        fn poll(&mut self, slot: usize) -> Result<Poll, LinkLost> {
            if let Some(e) = &self.fail_poll {
                return Err(LinkLost(e.clone()));
            }
            match self.completed[slot].take() {
                Some(n) => {
                    self.busy[slot] = None;
                    Ok(Poll::Done(n))
                }
                None => Ok(Poll::Pending),
            }
        }
    }

    fn ring() -> SlotRing<FakeBackend> {
        SlotRing::new(FakeBackend::default(), Arc::new(LinkCounters::new()))
    }

    /// The driver finishes every write that is in flight, in full.
    fn finish_all(r: &mut SlotRing<FakeBackend>) {
        for i in 0..SLOTS {
            if let Some(buf) = &r.backend.busy[i] {
                r.backend.completed[i] = Some(buf.len());
            }
        }
    }

    #[test]
    fn writes_go_round_the_16_slots_and_finished_ones_are_reused() {
        let mut r = ring();
        for n in 0..40u8 {
            // The driver keeps up: everything finished before the slot comes round again.
            finish_all(&mut r);
            r.write(&[n; 9]).unwrap();
        }
        let slots: Vec<usize> = r.backend.started.iter().map(|(s, _)| *s).collect();
        assert_eq!(
            &slots[..17],
            &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0]
        );
        assert_eq!(r.counters.bad_writes(), 0);
        assert!(r.in_flight() <= SLOTS);
    }

    #[test]
    fn a_frame_is_copied_into_its_slot_before_the_write_starts() {
        let mut r = ring();
        let frame = vec![0xA5, 0x5A, 1, 2, 3];
        r.write(&frame).unwrap();
        drop(frame); // the caller's buffer is gone; the slot has its own copy
        assert_eq!(
            r.backend.busy[0].as_deref(),
            Some(&[0xA5, 0x5A, 1, 2, 3][..])
        );
    }

    #[test]
    fn a_slot_is_never_reused_while_its_write_is_in_flight() {
        // `FakeBackend::start` panics on a busy slot: 100 writes against a driver that never
        // completes anything must drop frames, not overwrite buffers.
        let mut r = ring();
        for n in 0..(SLOTS as u8 + 20) {
            r.write(&[n; 4]).unwrap();
        }
        assert_eq!(r.backend.started.len(), SLOTS);
        assert_eq!(r.counters.bad_writes(), 20);
        assert_eq!(r.counters.stuck_writes(), 20);
    }

    #[test]
    fn zero_and_short_writes_are_counted() {
        let mut r = ring();
        // full, refused (pyserial returned 0), short, full: all completing at once
        r.backend
            .start_result
            .extend([Some(3), Some(0), Some(2), Some(3)]);
        for _ in 0..4 {
            r.write(b"abc").unwrap();
        }
        assert_eq!(r.counters.bad_writes(), 2);
        assert_eq!(r.in_flight(), 0);
    }

    #[test]
    fn a_short_completion_found_when_the_slot_is_reaped_is_counted_too() {
        let mut r = ring();
        for _ in 0..SLOTS {
            r.write(b"abc").unwrap();
        }
        r.backend.completed[0] = Some(1); // short
        r.backend.completed[1] = Some(0); // nothing
        r.backend.completed[2] = Some(3);
        for _ in 0..3 {
            r.write(b"abc").unwrap();
        }
        assert_eq!(r.counters.bad_writes(), 2);
    }

    #[test]
    fn a_driver_that_completes_nothing_for_64_writes_loses_the_link() {
        let mut r = ring();
        let mut lost_at = None;
        for n in 0..200 {
            if let Err(e) = r.write(&[0; 9]) {
                lost_at = Some((n, e));
                break;
            }
        }
        let (n, e) = lost_at.expect("the link was never declared lost");
        assert_eq!(n, SLOTS + STUCK_LIMIT as usize - 1);
        assert!(e.0.contains("64"), "{e}");
    }

    #[test]
    fn one_completion_in_between_resets_the_stuck_count() {
        let mut r = ring();
        for _ in 0..SLOTS {
            r.write(&[0; 9]).unwrap();
        }
        for round in 0..10 {
            // 40 stuck writes, then the driver wakes up for one slot, again and again: never lost
            for _ in 0..40 {
                r.write(&[0; 9]).unwrap();
            }
            let next = r.next;
            r.backend.completed[next] = Some(9);
            r.write(&[0; 9])
                .unwrap_or_else(|e| panic!("round {round}: {e}"));
        }
    }

    #[test]
    fn a_failed_start_or_a_failed_reap_is_a_lost_link() {
        let mut r = ring();
        r.backend.fail_start = Some("device removed".into());
        assert_eq!(r.write(b"abc").unwrap_err().0, "device removed");

        let mut r = ring();
        for _ in 0..SLOTS {
            r.write(b"abc").unwrap();
        }
        r.backend.fail_poll = Some("device removed".into());
        assert_eq!(r.write(b"abc").unwrap_err().0, "device removed");
    }

    #[test]
    fn a_frame_too_large_for_a_slot_is_refused() {
        let mut r = ring();
        assert!(r.write(&[0; SLOT_BYTES + 1]).is_err());
        assert!(r.write(&[0; SLOT_BYTES]).is_ok());
    }
}
