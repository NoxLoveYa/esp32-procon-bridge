//! Stuck-link watchdog: decides what to do when the Bluetooth link is up but 0x30 reports hardly get
//! through. Port of `firmware/src/link_watch.c` (docs/V2-DESIGN.md F65).
//!
//! Seen on a Switch 2: after a link power-mode change Bluedroid's BTM power manager can stay in
//! "pending" for ever (the controller never sent the mode-change event), L2CAP then sends nothing on
//! the link, every report is refused and the Switch, which gets nothing, never runs the handshake.
//! The watchdog is cause-agnostic: it only looks at progress (the count of accepted 0x30 reports) and
//! escalates, each step one stage more drastic:
//!
//! 1. `Repair` after `repair_ms` without a healthy window: fix the stack's power-mode state;
//! 2. `Disconnect` after `disconnect_ms`: drop the ACL link (the normal reconnect follows);
//! 3. `Restart` after `restart_ms`: the link is still there, restart the firmware.
//!
//! A window of `repair_ms` is healthy when at least [`MIN_REPORTS`] reports were accepted in it (a
//! real stream is 60 to 250 a second; a link that lets two a second through is not working). A
//! healthy window ends the spell. Each stage is returned once per spell. The thresholds must be
//! longer than the deliberate pauses (first report delay, sniff pause: about 350 ms) to be safe.
//! Times wrap safely.

#![deny(clippy::arithmetic_side_effects)]

use crate::time::Ms32;
use crate::tunables::Tunables;

/// Reports accepted in a window for the window to count as healthy.
pub const MIN_REPORTS: u32 = 10;

/// What [`LinkWatch::poll`] wants done now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchAction {
    None,
    Repair,
    Disconnect,
    Restart,
}

/// The three thresholds, in ms without a healthy window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchLimits {
    pub repair_ms: u32,
    pub disconnect_ms: u32,
    pub restart_ms: u32,
}

impl WatchLimits {
    /// `PROCON_WATCH_REPAIR_MS` 1500, `_DISCONNECT_MS` 2500, `_RESTART_MS` 4500.
    pub const DEFAULT: Self = Self::from_tunables(&Tunables::DEFAULT);

    pub const fn from_tunables(t: &Tunables) -> Self {
        Self {
            repair_ms: t.watch_repair_ms,
            disconnect_ms: t.watch_disconnect_ms,
            restart_ms: t.watch_restart_ms,
        }
    }
}

/// The watchdog state of one connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkWatch {
    /// End of the last healthy window, or the start of the spell.
    healthy_ms: Ms32,
    /// Start of the current window.
    window_ms: Ms32,
    /// Accepted count at the start of the current window.
    window_base: u32,
    /// Stages already returned in this spell (0..=3).
    stage: u8,
    /// A spell is running (the link was linked at the last poll).
    active: bool,
}

impl Default for LinkWatch {
    fn default() -> Self {
        Self::new()
    }
}

impl LinkWatch {
    /// Asleep until the first [`poll`](Self::poll) with `linked`.
    pub const fn new() -> Self {
        Self {
            healthy_ms: Ms32::ZERO,
            window_ms: Ms32::ZERO,
            window_base: 0,
            stage: 0,
            active: false,
        }
    }

    /// A new connection at `now`: starts a spell. `accepted` is the running count of accepted 0x30
    /// reports (it need not be 0).
    pub fn reset(&mut self, now: Ms32, accepted: u32) {
        self.healthy_ms = now;
        self.window_ms = now;
        self.window_base = accepted;
        self.stage = 0;
        self.active = true;
    }

    /// Poll now and then (every 100 to 500 ms). `linked`: the link is up and not closing; when it is
    /// not, the watchdog sleeps and starts a new spell the next time it is. `accepted`: the running
    /// count of accepted 0x30 reports. Returns the stage to run now, or [`WatchAction::None`].
    pub fn poll(
        &mut self,
        now: Ms32,
        linked: bool,
        accepted: u32,
        limits: &WatchLimits,
    ) -> WatchAction {
        if !linked {
            self.active = false;
            return WatchAction::None;
        }
        if !self.active {
            self.reset(now, accepted);
            return WatchAction::None;
        }

        // Windows of repair_ms: enough reports in one of them (reached early or at its end) is healthy.
        let in_window = now.wrapping_since(self.window_ms);
        if accepted.wrapping_sub(self.window_base) >= MIN_REPORTS {
            if in_window <= limits.repair_ms {
                self.healthy_ms = now;
                self.stage = 0;
            }
            self.window_ms = now;
            self.window_base = accepted;
        } else if in_window > limits.repair_ms {
            self.window_ms = now;
            self.window_base = accepted;
        }

        let stalled = now.wrapping_since(self.healthy_ms);
        if self.stage < 3 && stalled >= limits.restart_ms {
            self.stage = 3;
            return WatchAction::Restart;
        }
        if self.stage < 2 && stalled >= limits.disconnect_ms {
            self.stage = 2;
            return WatchAction::Disconnect;
        }
        if self.stage < 1 && stalled >= limits.repair_ms {
            self.stage = 1;
            return WatchAction::Repair;
        }
        WatchAction::None
    }

    /// Stages already returned in this spell (0..=3).
    pub const fn stage(&self) -> u8 {
        self.stage
    }

    /// A spell is running.
    pub const fn is_active(&self) -> bool {
        self.active
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects)]
mod tests {
    //! The 10 cases of `firmware/test/test_link_watch/test_link_watch.c`, same names without the
    //! `test_` prefix, same inputs, same asserted values.

    use super::*;

    const REPAIR: u32 = 1500;
    const DISCONNECT: u32 = 3500;
    const RESTART: u32 = 7000;
    const LIMITS: WatchLimits = WatchLimits {
        repair_ms: REPAIR,
        disconnect_ms: DISCONNECT,
        restart_ms: RESTART,
    };

    fn poll(w: &mut LinkWatch, now: u32, linked: bool, accepted: u32) -> WatchAction {
        w.poll(Ms32::new(now), linked, accepted, &LIMITS)
    }

    fn started(now: u32, accepted: u32) -> LinkWatch {
        let mut w = LinkWatch::new();
        w.reset(Ms32::new(now), accepted);
        w
    }

    #[test]
    fn a_working_stream_keeps_the_watchdog_quiet() {
        let mut w = started(1000, 0);
        let mut accepted = 0;
        let mut t = 1000;
        while t < 120_000 {
            accepted += 13; // 65 reports a second
            assert_eq!(poll(&mut w, t, true, accepted), WatchAction::None);
            t += 200;
        }
    }

    #[test]
    fn the_handshake_pace_is_healthy() {
        let mut w = started(0, 0);
        let mut accepted = 0;
        let mut t = 0;
        while t < 60_000 {
            accepted += 3; // 66 ms between reports: 15 a second
            assert_eq!(poll(&mut w, t, true, accepted), WatchAction::None);
            t += 200;
        }
    }

    #[test]
    fn no_progress_escalates_through_the_stages_once_each() {
        let mut w = started(1000, 5);
        assert_eq!(poll(&mut w, 1000 + REPAIR - 1, true, 5), WatchAction::None);
        assert_eq!(poll(&mut w, 1000 + REPAIR, true, 5), WatchAction::Repair);
        assert_eq!(
            poll(&mut w, 1000 + REPAIR + 200, true, 5),
            WatchAction::None
        ); // not again
        assert_eq!(
            poll(&mut w, 1000 + DISCONNECT - 1, true, 5),
            WatchAction::None
        );
        assert_eq!(
            poll(&mut w, 1000 + DISCONNECT, true, 5),
            WatchAction::Disconnect
        );
        assert_eq!(
            poll(&mut w, 1000 + DISCONNECT + 200, true, 5),
            WatchAction::None
        );
        assert_eq!(poll(&mut w, 1000 + RESTART - 1, true, 5), WatchAction::None);
        assert_eq!(poll(&mut w, 1000 + RESTART, true, 5), WatchAction::Restart);
        assert_eq!(
            poll(&mut w, 1000 + RESTART + 5000, true, 5),
            WatchAction::None
        );
    }

    #[test]
    fn a_trickle_is_not_progress() {
        // the link lets about 5 reports a second through (a repair that does not last): still stuck
        let mut w = started(0, 0);
        let mut accepted = 0;
        let (mut repaired, mut dropped, mut restarted) = (false, false, false);
        let mut t = 200;
        while t <= RESTART {
            accepted += 1;
            let a = poll(&mut w, t, true, accepted);
            repaired |= a == WatchAction::Repair;
            dropped |= a == WatchAction::Disconnect;
            restarted |= a == WatchAction::Restart;
            t += 200;
        }
        assert!(repaired);
        assert!(dropped);
        assert!(restarted);
    }

    #[test]
    fn a_late_poll_skips_to_the_stage_that_is_due() {
        let mut w = started(0, 0);
        assert_eq!(poll(&mut w, 4000, true, 0), WatchAction::Disconnect); // repair time passed unseen
        assert_eq!(poll(&mut w, 4200, true, 0), WatchAction::None); // repair is not run late
        assert_eq!(poll(&mut w, 9000, true, 0), WatchAction::Restart);
    }

    #[test]
    fn repair_that_works_ends_the_spell() {
        let mut w = started(0, 0);
        assert_eq!(poll(&mut w, REPAIR, true, 0), WatchAction::Repair);
        assert_eq!(poll(&mut w, REPAIR + 200, true, 40), WatchAction::None); // reports flow again ...
        assert_eq!(poll(&mut w, REPAIR + 400, true, 53), WatchAction::None); // ... a full window is healthy
                                                                             // a new stall counts from the healthy poll, with all stages available again
        let t0 = REPAIR + 400;
        assert_eq!(poll(&mut w, t0 + REPAIR - 1, true, 53), WatchAction::None);
        assert_eq!(poll(&mut w, t0 + REPAIR, true, 53), WatchAction::Repair);
    }

    #[test]
    fn not_linked_sleeps_and_restarts_the_spell() {
        let mut w = started(0, 0);
        assert_eq!(poll(&mut w, 10_000, false, 0), WatchAction::None); // link down: nothing, however long
        assert_eq!(poll(&mut w, 10_200, true, 0), WatchAction::None); // linked again: new spell starts here
        assert_eq!(
            poll(&mut w, 10_200 + REPAIR - 1, true, 0),
            WatchAction::None
        );
        assert_eq!(poll(&mut w, 10_200 + REPAIR, true, 0), WatchAction::Repair);
    }

    #[test]
    fn works_across_the_clock_wrap() {
        let start = 0xFFFF_FFFFu32 - 500;
        let mut w = started(start, 0);
        assert_eq!(
            poll(&mut w, start.wrapping_add(1000), true, 0),
            WatchAction::None
        ); // wrapped, 1000 ms elapsed
        assert_eq!(
            poll(&mut w, start.wrapping_add(REPAIR), true, 0),
            WatchAction::Repair
        );
    }

    #[test]
    fn accepted_counter_wrap_is_harmless() {
        let mut accepted = 0xFFFF_FFF0u32;
        let mut w = started(0, accepted);
        let mut t = 200;
        while t < 20_000 {
            accepted = accepted.wrapping_add(13);
            assert_eq!(poll(&mut w, t, true, accepted), WatchAction::None);
            t += 200;
        }
    }

    #[test]
    fn handshake_pauses_are_shorter_than_the_repair_time() {
        // first report delay 100 ms + sniff pause 250 ms + back-off 45 ms must stay under the first stage
        const { assert!(100 + 250 + 45 < REPAIR) };
        let d = WatchLimits::DEFAULT;
        assert!(100 + 250 + 45 < d.repair_ms);
    }

    // ---- new in the port ----

    #[test]
    fn the_default_limits_are_the_c_defaults() {
        assert_eq!(
            WatchLimits::DEFAULT,
            WatchLimits {
                repair_ms: 1500,
                disconnect_ms: 2500,
                restart_ms: 4500
            }
        );
        assert_eq!(MIN_REPORTS, 10);
    }

    #[test]
    fn a_new_watchdog_sleeps_until_it_is_linked() {
        let mut w = LinkWatch::new();
        assert!(!w.is_active());
        assert_eq!(poll(&mut w, 99_999, true, 0), WatchAction::None); // starts the spell, no stage
        assert!(w.is_active());
        assert_eq!(w.stage(), 0);
        assert_eq!(poll(&mut w, 99_999 + REPAIR, true, 0), WatchAction::Repair);
        assert_eq!(w.stage(), 1);
    }

    #[test]
    fn ten_reports_in_a_window_are_healthy_nine_are_not() {
        let mut w = started(0, 0);
        assert_eq!(poll(&mut w, 1000, true, 9), WatchAction::None);
        assert_eq!(poll(&mut w, REPAIR, true, 9), WatchAction::Repair);
        let mut w = started(0, 0);
        assert_eq!(poll(&mut w, 1000, true, 10), WatchAction::None); // healthy at t=1000
        assert_eq!(poll(&mut w, 1000 + REPAIR - 1, true, 10), WatchAction::None);
        assert_eq!(poll(&mut w, 1000 + REPAIR, true, 10), WatchAction::Repair);
    }
}
