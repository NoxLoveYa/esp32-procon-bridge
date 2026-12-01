//! The hand-off between `bridge-input` and the supervisor (design sections 4.2 and 6): one
//! [`input_channel`] call builds both ends.
//!
//! ```text
//! supervisor ── InputCtl ring (64) ─────────▶ bridge-input     settings, COMMAND/CONFIG frames, ping, stop
//! supervisor ── Handoff ring (4) ───────────▶ bridge-input     opened pad, link writer + LinkShared
//! bridge-input ── LiveState triple buffer ──▶ supervisor        latest state, written every report
//! bridge-input ── ReportSample ring (4096) ─▶ supervisor        interval + processing time per report
//! bridge-input ── PumpEvent ring (64) ──────▶ supervisor        pad/link lost, warnings (it logs them)
//! bridge-input ── InputShared atomics ──────▶ supervisor        counters, priority mode, presence flags
//! ```
//!
//! Everything on the input side is wait-free and allocation free: rtrb rings, `triple_buffer` and
//! atomics. No lock is shared with the supervisor or the UI. A full ring never blocks the input thread:
//! the item is dropped and counted ([`InputCounters::samples_dropped`], [`InputCounters::events_dropped`]).

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::Thread;

use rtrb::{Consumer, Producer, RingBuffer};

use crate::io::{
    Handoff, InputCtl, LiveState, ReportSample, CTL_RING_CAPACITY, HANDOFF_RING_CAPACITY,
    SAMPLE_RING_CAPACITY,
};
use crate::parse::Format;
use crate::sys::PriorityMode;

/// Capacity of the `bridge-input` -> supervisor event ring ([`PumpEvent`]).
pub const EVENT_RING_CAPACITY: usize = 64;

/// Something the supervisor has to know or log. Never sent per report. The `String`s are built only on
/// the failure path.
#[derive(Debug, Clone, PartialEq)]
pub enum PumpEvent {
    /// The pad's read failed: it was dropped (its rumble stopped first). Python `PadLost`.
    PadLost(String),
    /// A write failed or the RX side flagged an error: the writer was dropped. Python `LinkLost`.
    LinkLost(String),
    /// 20 reports in a row did not parse and none ever did: wrong layout? (Python's warning.)
    NotParsing {
        format: Format,
        first_byte: u8,
        len: usize,
    },
    /// 5 s without a report from a pad that never produced one (Python's "no reports yet").
    NoReports,
    /// The output report to the pad failed: rumble is off for this pad.
    RumbleFailed(String),
    /// `bridge-input` ended. `Some(message)` = it panicked.
    Exited { panic: Option<String> },
}

/// Counters written by `bridge-input` (relaxed atomics), read by the supervisor.
#[derive(Debug, Default)]
pub struct InputShared {
    reports: AtomicU64,
    keepalives: AtomicU64,
    unparsed: AtomicU64,
    ctl_frames: AtomicU64,
    rumble_writes: AtomicU64,
    stale_dropped: AtomicU64,
    samples_dropped: AtomicU64,
    events_dropped: AtomicU64,
    stop: AtomicBool,
    running: AtomicBool,
    pad_present: AtomicBool,
    link_present: AtomicBool,
    priority: AtomicU8,
    thread: OnceLock<Thread>,
}

/// A snapshot of [`InputShared`] counters. All counts only grow (they survive pad and link changes), so
/// per-second rates are differences.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputCounters {
    /// Pad reports parsed and sent (or processed without a link) so far.
    pub reports: u64,
    /// INPUT frames re-sent after 8 ms without a report.
    pub keepalives: u64,
    /// Reports the parser refused.
    pub unparsed: u64,
    /// COMMAND/CONFIG frames written.
    pub ctl_frames: u64,
    /// Output (rumble) reports written to the pad.
    pub rumble_writes: u64,
    /// Reports Windows had queued before a pad's first read, dropped so that only the newest was sent.
    pub stale_dropped: u64,
    /// [`ReportSample`]s lost because the supervisor did not drain the ring in time.
    pub samples_dropped: u64,
    /// [`PumpEvent`]s lost because the ring was full.
    pub events_dropped: u64,
}

impl InputShared {
    pub fn counters(&self) -> InputCounters {
        InputCounters {
            reports: self.reports.load(Ordering::Relaxed),
            keepalives: self.keepalives.load(Ordering::Relaxed),
            unparsed: self.unparsed.load(Ordering::Relaxed),
            ctl_frames: self.ctl_frames.load(Ordering::Relaxed),
            rumble_writes: self.rumble_writes.load(Ordering::Relaxed),
            stale_dropped: self.stale_dropped.load(Ordering::Relaxed),
            samples_dropped: self.samples_dropped.load(Ordering::Relaxed),
            events_dropped: self.events_dropped.load(Ordering::Relaxed),
        }
    }

    /// Pad reports processed so far (one atomic load; `counters()` reads them all).
    pub fn reports(&self) -> u64 {
        self.reports.load(Ordering::Relaxed)
    }

    /// The scheduling the input thread applied to itself; `None` until it has started.
    pub fn priority(&self) -> Option<PriorityMode> {
        PriorityMode::from_u8(self.priority.load(Ordering::Acquire))
    }

    /// The input thread is alive (set when it starts, cleared when it ends).
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// A pad is attached to the pump (it is being read).
    pub fn pad_present(&self) -> bool {
        self.pad_present.load(Ordering::Acquire)
    }

    /// A link writer is attached to the pump.
    pub fn link_present(&self) -> bool {
        self.link_present.load(Ordering::Acquire)
    }

    /// Ask the input thread to end after the current read (at most 8 ms) and wake it.
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake();
    }

    pub fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// Unpark the input thread (after a push into one of its rings while it idles without a pad).
    pub fn wake(&self) {
        if let Some(thread) = self.thread.get() {
            thread.unpark();
        }
    }

    // ---- input side (crate private: only the pump writes these)

    pub(crate) fn count_report(&self) {
        self.reports.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn count_keepalive(&self) {
        self.keepalives.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn count_unparsed(&self) {
        self.unparsed.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn count_ctl_frame(&self) {
        self.ctl_frames.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn count_rumble_write(&self) {
        self.rumble_writes.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn count_stale(&self, n: u32) {
        if n > 0 {
            self.stale_dropped
                .fetch_add(u64::from(n), Ordering::Relaxed);
        }
    }

    pub(crate) fn count_sample_dropped(&self) {
        self.samples_dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn count_event_dropped(&self) {
        self.events_dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn set_pad_present(&self, v: bool) {
        self.pad_present.store(v, Ordering::Release);
    }

    pub(crate) fn set_link_present(&self, v: bool) {
        self.link_present.store(v, Ordering::Release);
    }

    pub(crate) fn set_running(&self, v: bool) {
        self.running.store(v, Ordering::Release);
    }

    pub(crate) fn set_priority(&self, mode: PriorityMode) {
        self.priority.store(mode.to_u8(), Ordering::Release);
    }

    pub(crate) fn register_thread(&self, thread: Thread) {
        let _ = self.thread.set(thread);
    }
}

/// The `bridge-input` side: owned by the pump.
pub struct InputEnds {
    pub(crate) ctl: Consumer<InputCtl>,
    pub(crate) handoff: Consumer<Handoff>,
    pub(crate) live: triple_buffer::Input<LiveState>,
    pub(crate) samples: Producer<ReportSample>,
    pub(crate) events: Producer<PumpEvent>,
    pub(crate) shared: Arc<InputShared>,
}

/// The supervisor side. Every method is non-blocking.
pub struct SupervisorEnds {
    ctl: Producer<InputCtl>,
    handoff: Producer<Handoff>,
    live: triple_buffer::Output<LiveState>,
    samples: Consumer<ReportSample>,
    events: Consumer<PumpEvent>,
    shared: Arc<InputShared>,
}

/// Build both ends of the input hand-off.
pub fn input_channel() -> (InputEnds, SupervisorEnds) {
    let (ctl_tx, ctl_rx) = RingBuffer::new(CTL_RING_CAPACITY);
    let (handoff_tx, handoff_rx) = RingBuffer::new(HANDOFF_RING_CAPACITY);
    let (samples_tx, samples_rx) = RingBuffer::new(SAMPLE_RING_CAPACITY);
    let (events_tx, events_rx) = RingBuffer::new(EVENT_RING_CAPACITY);
    let (live_in, live_out) = triple_buffer::triple_buffer(&LiveState::default());
    let shared = Arc::new(InputShared::default());
    (
        InputEnds {
            ctl: ctl_rx,
            handoff: handoff_rx,
            live: live_in,
            samples: samples_tx,
            events: events_tx,
            shared: Arc::clone(&shared),
        },
        SupervisorEnds {
            ctl: ctl_tx,
            handoff: handoff_tx,
            live: live_out,
            samples: samples_rx,
            events: events_rx,
            shared,
        },
    )
}

impl SupervisorEnds {
    pub fn shared(&self) -> &Arc<InputShared> {
        &self.shared
    }

    /// Queue a control message and wake the input thread. `Err` returns it when the 64-slot ring is full.
    /// (`InputCtl` is `Copy` and carries the touchpad settings, a few hundred bytes: boxing it would make
    /// the input thread free memory.)
    #[allow(clippy::result_large_err)]
    pub fn send(&mut self, ctl: InputCtl) -> Result<(), InputCtl> {
        match self.ctl.push(ctl) {
            Ok(()) => {
                self.shared.wake();
                Ok(())
            }
            Err(rtrb::PushError::Full(ctl)) => Err(ctl),
        }
    }

    /// Hand a pad or a link to the input thread and wake it. `Err` returns it (boxed: it is large) when
    /// the 4-slot ring is full; the input thread drains it at the top of every loop, so that means it is
    /// not running.
    pub fn hand_off(&mut self, handoff: Handoff) -> Result<(), Box<Handoff>> {
        match self.handoff.push(handoff) {
            Ok(()) => {
                self.shared.wake();
                Ok(())
            }
            Err(rtrb::PushError::Full(handoff)) => Err(Box::new(handoff)),
        }
    }

    /// The newest live state (the triple buffer's latest published value).
    pub fn live(&mut self) -> &LiveState {
        self.live.read()
    }

    /// Hand every queued [`ReportSample`] to `f`, oldest first; returns how many. The supervisor calls
    /// this on its 30 Hz tick (about 8 samples per call at 250 Hz; the ring holds 16 s).
    pub fn drain_samples(&mut self, mut f: impl FnMut(ReportSample)) -> usize {
        let mut n = 0;
        while let Ok(sample) = self.samples.pop() {
            f(sample);
            n += 1;
        }
        n
    }

    /// Hand every queued [`PumpEvent`] to `f`, oldest first.
    pub fn drain_events(&mut self, mut f: impl FnMut(PumpEvent)) -> usize {
        let mut n = 0;
        while let Ok(event) = self.events.pop() {
            f(event);
            n += 1;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_start_at_zero_and_follow_the_pump() {
        let (ends, mut sup) = input_channel();
        assert_eq!(sup.shared().counters(), InputCounters::default());
        assert_eq!(sup.shared().priority(), None);
        ends.shared.count_report();
        ends.shared.count_report();
        ends.shared.count_keepalive();
        ends.shared.set_pad_present(true);
        ends.shared.set_priority(PriorityMode::TimeCritical);
        let c = sup.shared().counters();
        assert_eq!((c.reports, c.keepalives), (2, 1));
        assert!(sup.shared().pad_present() && !sup.shared().link_present());
        assert_eq!(sup.shared().priority(), Some(PriorityMode::TimeCritical));
        assert_eq!(sup.live().reports, 0);
    }

    #[test]
    fn the_control_ring_reports_full_instead_of_blocking() {
        let (_ends, mut sup) = input_channel();
        for _ in 0..CTL_RING_CAPACITY {
            assert!(sup.send(InputCtl::Ping(true)).is_ok());
        }
        assert!(matches!(
            sup.send(InputCtl::Ping(false)),
            Err(InputCtl::Ping(false))
        ));
    }

    #[test]
    fn live_state_and_samples_cross_to_the_supervisor() {
        let (mut ends, mut sup) = input_channel();
        let live = LiveState {
            reports: 7,
            ..LiveState::default()
        };
        ends.live.write(live);
        assert_eq!(sup.live().reports, 7);
        ends.samples
            .push(ReportSample {
                interval: 0.004,
                proc: 0.00003,
            })
            .unwrap();
        let mut seen = Vec::new();
        assert_eq!(sup.drain_samples(|s| seen.push(s)), 1);
        assert_eq!(seen[0].interval, 0.004);
        ends.events.push(PumpEvent::NoReports).unwrap();
        let mut events = Vec::new();
        sup.drain_events(|e| events.push(e));
        assert_eq!(events, vec![PumpEvent::NoReports]);
    }

    #[test]
    fn stop_is_visible_and_wake_without_a_thread_is_harmless() {
        let (ends, sup) = input_channel();
        assert!(!ends.shared.stop_requested());
        sup.shared().request_stop();
        assert!(ends.shared.stop_requested());
    }
}
