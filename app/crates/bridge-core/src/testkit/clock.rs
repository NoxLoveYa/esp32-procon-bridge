//! Virtual time for tests: the semantics of `Clock` in `pc/tests/test_bridge.py`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::io::Clock;

type Hook = Arc<dyn Fn() + Send + Sync>;

/// A `Clock` that only moves when told to. `advance` runs the registered hooks after every step, which
/// is how a fake serial port answers "while time passes".
pub struct VirtualClock {
    bits: AtomicU64,
    hooks: Mutex<Vec<Hook>>,
}

impl VirtualClock {
    /// Where the Python `Clock` starts.
    pub const START: f64 = 1000.0;

    pub fn new() -> Self {
        VirtualClock::at(Self::START)
    }

    pub fn at(t: f64) -> Self {
        VirtualClock {
            bits: AtomicU64::new(t.to_bits()),
            hooks: Mutex::new(Vec::new()),
        }
    }

    /// Move time forward by `seconds`, then run the hooks.
    pub fn advance(&self, seconds: f64) {
        let mut cur = self.bits.load(Ordering::Acquire);
        while let Err(seen) = self.bits.compare_exchange_weak(
            cur,
            (f64::from_bits(cur) + seconds).to_bits(),
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            cur = seen;
        }
        // Snapshot first: a hook may call `advance` or `add_hook` itself.
        let hooks: Vec<Hook> = self.hooks.lock().unwrap_or_else(|e| e.into_inner()).clone();
        for hook in hooks {
            hook();
        }
    }

    /// `time.sleep`: advance by `max(0, seconds)`.
    pub fn sleep(&self, seconds: f64) {
        self.advance(seconds.max(0.0));
    }

    /// Run `hook` after every advance.
    pub fn add_hook(&self, hook: impl Fn() + Send + Sync + 'static) {
        self.hooks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::new(hook));
    }
}

impl Default for VirtualClock {
    fn default() -> Self {
        VirtualClock::new()
    }
}

impl Clock for VirtualClock {
    fn now(&self) -> f64 {
        f64::from_bits(self.bits.load(Ordering::Acquire))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn time_only_moves_when_advanced_and_hooks_run_after_each_step() {
        let c = Arc::new(VirtualClock::new());
        assert_eq!(c.now(), 1000.0);
        let seen = Arc::new(AtomicUsize::new(0));
        let (c2, seen2) = (Arc::clone(&c), Arc::clone(&seen));
        c.add_hook(move || {
            assert!(c2.now() > 1000.0);
            seen2.fetch_add(1, Ordering::Relaxed);
        });
        c.advance(0.5);
        c.sleep(-1.0); // a negative sleep is a zero advance
        c.sleep(0.25);
        assert_eq!(c.now(), 1000.75);
        assert_eq!(seen.load(Ordering::Relaxed), 3);
    }
}
