//! Windows tuning (design section 4.6): `timeBeginPeriod`, the power-throttling opt-out, the process
//! priority class, MMCSS for the input thread, the RX thread's priority.
//!
//! Every call is best effort: a failure leaves that step unapplied and is reported in the returned
//! report or mode, never an error (Python's `tune_windows` did the same).

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::time::Instant;

use windows::core::w;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority,
    GetCurrentProcess, GetCurrentThread, GetPriorityClass, GetThreadPriority,
    ProcessPowerThrottling, SetPriorityClass, SetProcessInformation, SetThreadInformation,
    SetThreadPriority, ThreadPowerThrottling, WaitForSingleObject, AVRT_PRIORITY_HIGH,
    HIGH_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_CREATION_FLAGS,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
    THREAD_POWER_THROTTLING_CURRENT_VERSION, THREAD_POWER_THROTTLING_EXECUTION_SPEED,
    THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_TIME_CRITICAL,
};

use super::{PriorityMode, PriorityPref, ProcessTuningReport, TimerResolution, WaitProbe};

#[link(name = "ntdll", kind = "raw-dylib")]
extern "system" {
    /// `NtQueryTimerResolution(Maximum, Minimum, Current)`: the maximum is the coarsest period.
    fn NtQueryTimerResolution(maximum: *mut u32, minimum: *mut u32, current: *mut u32) -> i32;
}

/// What [`tune_process`] changed, so that dropping it can undo exactly that.
pub struct ProcessGuard {
    timer: bool,
    throttling: bool,
    previous_class: Option<u32>,
}

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        // SAFETY: plain Win32 calls on the current process; no pointers escape.
        unsafe {
            if let Some(class) = self.previous_class {
                let _ = SetPriorityClass(GetCurrentProcess(), PROCESS_CREATION_FLAGS(class));
            }
            if self.throttling {
                // ControlMask 0: the system manages throttling and the timer rule again.
                let state = PROCESS_POWER_THROTTLING_STATE {
                    Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                    ControlMask: 0,
                    StateMask: 0,
                };
                let _ = SetProcessInformation(
                    GetCurrentProcess(),
                    ProcessPowerThrottling,
                    (&raw const state).cast::<c_void>(),
                    std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                );
            }
            if self.timer {
                timeEndPeriod(1);
            }
        }
    }
}

pub fn tune_process() -> (ProcessGuard, ProcessTuningReport) {
    let mut guard = ProcessGuard {
        timer: false,
        throttling: false,
        previous_class: None,
    };
    let mut report = ProcessTuningReport::default();
    // SAFETY: plain Win32 calls on the current process; the state struct outlives the call.
    unsafe {
        // timeBeginPeriod returns TIMERR_NOERROR (0) on success.
        if timeBeginPeriod(1) == 0 {
            guard.timer = true;
            report.timer_1ms = true;
        }
        // Without this opt-out Windows 11 ignores timeBeginPeriod for a process whose windows are all
        // hidden (a tray app), and EcoQoS may slow the process down.
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            StateMask: 0,
        };
        if SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast::<c_void>(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
        .is_ok()
        {
            guard.throttling = true;
            report.power_throttling_off = true;
        }
        let previous = GetPriorityClass(GetCurrentProcess());
        if SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS).is_ok() {
            report.high_priority = true;
            // Restore what the process had (normally NORMAL_PRIORITY_CLASS).
            guard.previous_class = Some(if previous == 0 {
                NORMAL_PRIORITY_CLASS.0
            } else {
                previous
            });
        }
    }
    (guard, report)
}

/// Leaves MMCSS when dropped.
pub struct ThreadGuard {
    mmcss: Option<HANDLE>,
}

impl Drop for ThreadGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.mmcss.take() {
            // SAFETY: `handle` came from AvSetMmThreadCharacteristicsW on this thread.
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(handle);
            }
        }
    }
}

/// EcoQoS off for the calling thread.
fn thread_power_throttling_off() {
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: the state struct outlives the call.
    unsafe {
        let _ = SetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            (&raw const state).cast::<c_void>(),
            std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

fn try_mmcss() -> Option<HANDLE> {
    let mut task_index = 0u32;
    // SAFETY: `task_index` outlives the call; the handle is reverted by `ThreadGuard`.
    unsafe {
        let handle = AvSetMmThreadCharacteristicsW(w!("Games"), &mut task_index).ok()?;
        if AvSetMmThreadPriority(handle, AVRT_PRIORITY_HIGH).is_err() {
            let _ = AvRevertMmThreadCharacteristics(handle);
            return None;
        }
        Some(handle)
    }
}

fn try_time_critical() -> bool {
    // SAFETY: plain call on the current thread.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL).is_ok() }
}

pub fn tune_input_thread(pref: PriorityPref) -> (ThreadGuard, PriorityMode) {
    let mut guard = ThreadGuard { mmcss: None };
    let mut mode = PriorityMode::Normal;
    if pref == PriorityPref::Mmcss {
        if let Some(handle) = try_mmcss() {
            guard.mmcss = Some(handle);
            mode = PriorityMode::MmcssGamesHigh;
        }
    }
    if mode == PriorityMode::Normal && pref != PriorityPref::Normal && try_time_critical() {
        mode = PriorityMode::TimeCritical;
    }
    thread_power_throttling_off();
    (guard, mode)
}

pub fn tune_rx_thread() -> bool {
    // SAFETY: plain call on the current thread.
    let raised = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST).is_ok() };
    thread_power_throttling_off();
    raised
}

pub fn timer_resolution() -> Option<TimerResolution> {
    let (mut coarsest, mut finest, mut current) = (0u32, 0u32, 0u32);
    // SAFETY: three valid out pointers; the call has no other effect.
    let status = unsafe { NtQueryTimerResolution(&mut coarsest, &mut finest, &mut current) };
    (status >= 0).then_some(TimerResolution {
        finest_100ns: finest,
        coarsest_100ns: coarsest,
        current_100ns: current,
    })
}

pub fn probe_wait(timeout_ms: u32, iterations: u32) -> WaitProbe {
    // The current process's pseudo handle is signalled only when the process exits, so waiting on it
    // always times out: the same kernel wait as hidapi's `WaitForSingleObject(event, timeout)`, without
    // creating an event (which needs the `Win32_Security` windows feature).
    let mut total = 0.0f64;
    let mut max = 0.0f64;
    for _ in 0..iterations {
        let t = Instant::now();
        // SAFETY: waiting on a pseudo handle has no side effect.
        unsafe {
            WaitForSingleObject(GetCurrentProcess(), timeout_ms);
        }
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
    // SAFETY: plain call on the current thread.
    Some(unsafe { GetThreadPriority(GetCurrentThread()) })
}
