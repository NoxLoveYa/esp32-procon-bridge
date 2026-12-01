//! No-op tuning for platforms without the Windows calls (the crate builds and tests on Linux).

use std::time::{Duration, Instant};

use super::{PriorityMode, PriorityPref, ProcessTuningReport, TimerResolution, WaitProbe};

pub struct ProcessGuard;
pub struct ThreadGuard;

pub fn tune_process() -> (ProcessGuard, ProcessTuningReport) {
    (ProcessGuard, ProcessTuningReport::default())
}

pub fn tune_input_thread(_pref: PriorityPref) -> (ThreadGuard, PriorityMode) {
    (ThreadGuard, PriorityMode::Normal)
}

pub fn tune_rx_thread() -> bool {
    false
}

pub fn timer_resolution() -> Option<TimerResolution> {
    None
}

pub fn probe_wait(timeout_ms: u32, iterations: u32) -> WaitProbe {
    let mut total = 0.0f64;
    let mut max = 0.0f64;
    for _ in 0..iterations {
        let t = Instant::now();
        std::thread::sleep(Duration::from_millis(u64::from(timeout_ms)));
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        total += ms;
        max = max.max(ms);
    }
    WaitProbe {
        avg_ms: if iterations == 0 {
            0.0
        } else {
            total / f64::from(iterations)
        },
        max_ms: max,
    }
}

pub fn thread_priority_value() -> Option<i32> {
    None
}
