//! Platform tuning (design section 4.6): timer resolution, power-throttling opt-out, process priority,
//! the input thread's scheduling class and the RX thread's priority.
//!
//! The platform-independent types live here; `win` holds the Windows calls (the only place besides
//! `link::win` that allows unsafe code). On other platforms every call is a no-op that reports "not
//! applied", so the crate and its tests build on Linux.
//!
//! Lifetime: [`tune_process`] when the bridge starts (the guard undoes it when it is dropped, i.e. when the
//! bridge stops); [`tune_input_thread`] and [`tune_rx_thread`] on the thread they tune, at its start.

#[cfg(windows)]
pub mod win;
#[cfg(windows)]
use win as imp;

#[cfg(not(windows))]
mod other;
#[cfg(not(windows))]
use other as imp;

use std::time::Duration;

/// How the input thread was scheduled. The strings are the `BridgeState.priority` values of the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriorityMode {
    /// Nothing applied (not Windows, or the calls failed, or `normal` was asked for).
    Normal,
    /// `THREAD_PRIORITY_TIME_CRITICAL`.
    TimeCritical,
    /// MMCSS task "Games" with `AVRT_PRIORITY_HIGH`.
    MmcssGamesHigh,
}

impl PriorityMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            PriorityMode::Normal => "normal",
            PriorityMode::TimeCritical => "time-critical",
            PriorityMode::MmcssGamesHigh => "mmcss-games-high",
        }
    }

    /// Stored in an `AtomicU8` by the input thread: 0 is "not applied yet", see [`PriorityMode::from_u8`].
    pub const fn to_u8(self) -> u8 {
        match self {
            PriorityMode::Normal => 1,
            PriorityMode::TimeCritical => 2,
            PriorityMode::MmcssGamesHigh => 3,
        }
    }

    pub const fn from_u8(v: u8) -> Option<PriorityMode> {
        match v {
            1 => Some(PriorityMode::Normal),
            2 => Some(PriorityMode::TimeCritical),
            3 => Some(PriorityMode::MmcssGamesHigh),
            _ => None,
        }
    }
}

impl std::fmt::Display for PriorityMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What to ask for (`headless --priority mmcss|tc|normal`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriorityPref {
    /// MMCSS "Games"/High, falling back to TIME_CRITICAL when MMCSS refuses.
    Mmcss,
    /// TIME_CRITICAL only.
    TimeCritical,
    /// Leave the thread alone.
    Normal,
}

/// The default of the app. WP10 flips this one constant when the A/B measurement says TIME_CRITICAL has
/// the better tail (design section 4.6).
pub const DEFAULT_PRIORITY: PriorityPref = PriorityPref::Mmcss;

impl PriorityPref {
    pub fn from_name(name: &str) -> Option<PriorityPref> {
        match name.to_ascii_lowercase().as_str() {
            "mmcss" => Some(PriorityPref::Mmcss),
            "tc" | "time-critical" | "timecritical" => Some(PriorityPref::TimeCritical),
            "normal" => Some(PriorityPref::Normal),
            _ => None,
        }
    }
}

impl Default for PriorityPref {
    fn default() -> Self {
        DEFAULT_PRIORITY
    }
}

/// What [`tune_process`] managed to apply.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcessTuningReport {
    /// `timeBeginPeriod(1)` succeeded.
    pub timer_1ms: bool,
    /// The process opted out of power throttling and of the "ignore the timer request while no window is
    /// visible" rule (`PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION`, EcoQoS off).
    pub power_throttling_off: bool,
    /// The process priority class is HIGH.
    pub high_priority: bool,
}

impl ProcessTuningReport {
    /// One log line, like the first line of Python's `tune_windows`.
    pub fn describe(&self) -> String {
        let mut done = Vec::new();
        if self.timer_1ms {
            done.push("timer 1 ms");
        }
        if self.power_throttling_off {
            done.push("power throttling off");
        }
        if self.high_priority {
            done.push("process HIGH");
        }
        if done.is_empty() {
            "no process tuning applied".to_string()
        } else {
            done.join(", ")
        }
    }
}

/// Process-wide tuning while the bridge runs; dropping the guard undoes it (`timeEndPeriod(1)`, the
/// previous priority class, power throttling back to system managed).
#[must_use = "the tuning is undone when the guard is dropped"]
pub struct ProcessTuning {
    report: ProcessTuningReport,
    _guard: imp::ProcessGuard,
}

impl ProcessTuning {
    pub fn report(&self) -> ProcessTuningReport {
        self.report
    }
}

/// Apply the process-wide tuning (design section 4.6, items 1 to 3).
pub fn tune_process() -> ProcessTuning {
    let (guard, report) = imp::tune_process();
    ProcessTuning {
        report,
        _guard: guard,
    }
}

/// The input thread's scheduling; dropping it leaves MMCSS.
#[must_use = "the MMCSS registration ends when the guard is dropped"]
pub struct ThreadTuning {
    mode: PriorityMode,
    _guard: imp::ThreadGuard,
}

impl ThreadTuning {
    pub fn mode(&self) -> PriorityMode {
        self.mode
    }
}

/// Tune the calling thread as `bridge-input` (design section 4.6, item 4): MMCSS "Games" at high priority,
/// else TIME_CRITICAL, per `pref`; always EcoQoS off.
pub fn tune_input_thread(pref: PriorityPref) -> ThreadTuning {
    let (guard, mode) = imp::tune_input_thread(pref);
    ThreadTuning {
        mode,
        _guard: guard,
    }
}

/// Tune the calling thread as `bridge-rx` (item 5): `THREAD_PRIORITY_HIGHEST` and EcoQoS off. Returns
/// whether the priority was raised.
pub fn tune_rx_thread() -> bool {
    imp::tune_rx_thread()
}

/// System timer resolution in 100 ns units (`NtQueryTimerResolution`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimerResolution {
    /// The finest period the system supports (e.g. 5000 = 0.5 ms).
    pub finest_100ns: u32,
    /// The coarsest period (e.g. 156250 = 15.625 ms).
    pub coarsest_100ns: u32,
    /// The period in force now, system wide.
    pub current_100ns: u32,
}

impl TimerResolution {
    pub fn current_ms(&self) -> f64 {
        f64::from(self.current_100ns) / 10_000.0
    }
}

/// The system timer resolution now; `None` when it cannot be read (not Windows).
pub fn timer_resolution() -> Option<TimerResolution> {
    imp::timer_resolution()
}

/// Result of [`probe_wait`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaitProbe {
    pub avg_ms: f64,
    pub max_ms: f64,
}

/// Block `iterations` times on an event that is never signalled, with a `timeout_ms` timeout, and report
/// how long the waits really took. That is the call hidapi makes for its 8 ms keep-alive, so it shows the
/// timer granularity this process gets (15.6 ms without the tuning, about 1 ms with it). The thread
/// `sleep` of Rust's std is not a probe: it uses a high-resolution timer that ignores the resolution.
pub fn probe_wait(timeout_ms: u32, iterations: u32) -> WaitProbe {
    imp::probe_wait(timeout_ms, iterations)
}

/// The scheduling priority value of the calling thread (Windows `GetThreadPriority`: 15 = TIME_CRITICAL,
/// 2 = HIGHEST, 0 = normal), for diagnostics.
pub fn thread_priority_value() -> Option<i32> {
    imp::thread_priority_value()
}

/// `park_timeout` of the idle input thread (design section 4.3, rule 4).
pub const IDLE_PARK: Duration = Duration::from_millis(50);
