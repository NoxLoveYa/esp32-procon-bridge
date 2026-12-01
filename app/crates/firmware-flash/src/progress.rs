//! Progress events and the mapping from espflash's `ProgressCallbacks`.
//!
//! `FlashProgress` serialises to the `FlashProgress` type of `app/src/api.ts`. For the `writing`
//! and `verifying` stages `done` and `total` count bytes of the whole job, so one bar covers all
//! three images.

use std::time::{Duration, Instant};

use espflash::target::ProgressCallbacks;
use serde::{Deserialize, Serialize};

use crate::plan::FlashPlan;

/// Stage of the job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// Opening the port and reaching the ROM loader.
    Connecting,
    /// Erasing the NVS range (only when asked).
    Erasing,
    /// Sending an image.
    Writing,
    /// Comparing flash and image checksums.
    Verifying,
    /// Rebooting into the new firmware.
    Resetting,
    /// Finished.
    Done,
    /// Stopped by an error.
    Error,
}

/// One progress event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashProgress {
    /// Where the job is.
    pub stage: Stage,
    /// File being written or verified.
    pub segment: Option<String>,
    /// Bytes done of the whole job (0 outside writing and verifying).
    pub done: u64,
    /// Bytes of the whole job (0 outside writing and verifying).
    pub total: u64,
    /// Text for the user: the error, or a note such as "unchanged, skipped".
    pub message: Option<String>,
}

impl FlashProgress {
    /// An event with no byte counts.
    pub fn stage(stage: Stage) -> FlashProgress {
        FlashProgress {
            stage,
            segment: None,
            done: 0,
            total: 0,
            message: None,
        }
    }

    /// An event with a message.
    pub fn with_message(stage: Stage, message: impl Into<String>) -> FlashProgress {
        FlashProgress {
            message: Some(message.into()),
            ..FlashProgress::stage(stage)
        }
    }
}

/// Events at most this often while bytes move (stage changes always go out).
pub const MIN_UPDATE_INTERVAL: Duration = Duration::from_millis(100);

/// Turns espflash callbacks into `FlashProgress` events.
///
/// espflash calls, per image: `init(addr, chunks)`, `update(n)` per chunk, `verifying()`, then
/// `finish(skipped)`. An image whose MD5 already matches only gets `finish(true)`.
pub struct ProgressMapper<'a> {
    names: Vec<(&'static str, u64)>,
    total: u64,
    base: u64,
    index: usize,
    chunks: usize,
    min_interval: Duration,
    last_emit: Option<Instant>,
    emit: &'a mut dyn FnMut(FlashProgress),
}

impl<'a> ProgressMapper<'a> {
    /// Mapper for the writes of a plan.
    pub fn new(
        plan: &FlashPlan,
        min_interval: Duration,
        emit: &'a mut dyn FnMut(FlashProgress),
    ) -> ProgressMapper<'a> {
        ProgressMapper {
            names: plan
                .writes
                .iter()
                .map(|w| (w.name(), u64::from(w.len())))
                .collect(),
            total: plan.total_bytes(),
            base: 0,
            index: 0,
            chunks: 1,
            min_interval,
            last_emit: None,
            emit,
        }
    }

    fn current(&self) -> (&'static str, u64) {
        self.names.get(self.index).copied().unwrap_or(("", 0))
    }

    fn send(&mut self, stage: Stage, done: u64, message: Option<String>) {
        let (name, _) = self.current();
        self.last_emit = Some(Instant::now());
        (self.emit)(FlashProgress {
            stage,
            segment: (!name.is_empty()).then(|| name.to_string()),
            done: done.min(self.total),
            total: self.total,
            message,
        });
    }
}

impl ProgressCallbacks for ProgressMapper<'_> {
    fn init(&mut self, _addr: u32, total: usize) {
        self.chunks = total.max(1);
        self.send(Stage::Writing, self.base, None);
    }

    fn update(&mut self, current: usize) {
        let due = self
            .last_emit
            .is_none_or(|t| t.elapsed() >= self.min_interval);
        if !due {
            return;
        }
        let (_, len) = self.current();
        let in_image = len * current.min(self.chunks) as u64 / self.chunks as u64;
        self.send(Stage::Writing, self.base + in_image, None);
    }

    fn verifying(&mut self) {
        let (_, len) = self.current();
        self.send(Stage::Verifying, self.base + len, None);
    }

    fn finish(&mut self, skipped: bool) {
        let (_, len) = self.current();
        self.base += len;
        let note = skipped.then(|| "unchanged, skipped".to_string());
        self.send(Stage::Writing, self.base, note);
        self.index += 1;
        if self.index >= self.names.len() {
            // espflash resets the board right after the last image.
            self.last_emit = None;
            (self.emit)(FlashProgress::stage(Stage::Resetting));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::images::tests::good_images;

    fn plan() -> FlashPlan {
        FlashPlan::build(&good_images(), false).unwrap()
    }

    #[test]
    fn stage_serialises_lowercase_like_the_front_end_type() {
        let p = FlashProgress::with_message(Stage::Error, "boom");
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(json["stage"], "error");
        assert_eq!(json["segment"], serde_json::Value::Null);
        assert_eq!(json["done"], 0);
        assert_eq!(json["message"], "boom");
    }

    #[test]
    fn maps_a_full_write_with_verify_to_overall_bytes() {
        let plan = plan();
        let total = plan.total_bytes();
        let mut events = Vec::new();
        {
            let mut emit = |p: FlashProgress| events.push(p);
            let mut m = ProgressMapper::new(&plan, Duration::ZERO, &mut emit);
            for w in &plan.writes {
                m.init(w.offset, 4);
                for chunk in 1..=4 {
                    m.update(chunk);
                }
                m.verifying();
                m.finish(false);
            }
        }
        // monotonic and bounded
        let counts: Vec<u64> = events
            .iter()
            .filter(|e| matches!(e.stage, Stage::Writing | Stage::Verifying))
            .map(|e| e.done)
            .collect();
        assert!(counts.windows(2).all(|w| w[0] <= w[1]), "{counts:?}");
        assert_eq!(*counts.last().unwrap(), total);
        assert!(events.iter().all(|e| e.total == 0 || e.total == total));
        // names follow the images
        let names: Vec<&str> = events
            .iter()
            .filter(|e| e.stage == Stage::Verifying)
            .map(|e| e.segment.as_deref().unwrap())
            .collect();
        assert_eq!(names, ["bootloader.bin", "partitions.bin", "firmware.bin"]);
        // the last event announces the reset
        assert_eq!(events.last().unwrap().stage, Stage::Resetting);
    }

    #[test]
    fn skipped_image_is_reported_and_counts_as_done() {
        let plan = plan();
        let mut events = Vec::new();
        {
            let mut emit = |p: FlashProgress| events.push(p);
            let mut m = ProgressMapper::new(&plan, Duration::ZERO, &mut emit);
            m.finish(true); // bootloader unchanged
        }
        assert_eq!(events[0].stage, Stage::Writing);
        assert_eq!(events[0].message.as_deref(), Some("unchanged, skipped"));
        assert_eq!(events[0].segment.as_deref(), Some("bootloader.bin"));
        assert_eq!(events[0].done, u64::from(plan.writes[0].len()));
    }

    #[test]
    fn updates_are_throttled_but_stage_changes_are_not() {
        let plan = plan();
        let mut events = Vec::new();
        {
            let mut emit = |p: FlashProgress| events.push(p);
            let mut m = ProgressMapper::new(&plan, Duration::from_secs(3600), &mut emit);
            m.init(0x1000, 100);
            for chunk in 1..=100 {
                m.update(chunk);
            }
            m.verifying();
            m.finish(false);
        }
        // init + verifying + finish (+ none of the 100 updates, which come within the interval)
        let writing = events.iter().filter(|e| e.stage == Stage::Writing).count();
        assert_eq!(writing, 2, "{events:?}");
        assert_eq!(
            events
                .iter()
                .filter(|e| e.stage == Stage::Verifying)
                .count(),
            1
        );
    }

    #[test]
    fn a_single_chunk_image_cannot_divide_by_zero() {
        let plan = plan();
        let mut events = Vec::new();
        let mut emit = |p: FlashProgress| events.push(p);
        let mut m = ProgressMapper::new(&plan, Duration::ZERO, &mut emit);
        m.init(0x1000, 0);
        m.update(0);
        m.update(7); // more than announced
        m.finish(false);
    }
}
