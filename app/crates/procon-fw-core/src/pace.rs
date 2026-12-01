//! Timing rules of the 0x30 send task. Port of `firmware/src/pace.c` (docs/V2-DESIGN.md F34, F35,
//! F38): pure functions over times, no clock of its own, nothing to lock.
//!
//! Times are microseconds of the platform clock truncated to 32 bits ([`Us32`], wrap-safe
//! differences, good for spans under 35 minutes); hold times are milliseconds ([`Ms32`]). A "last
//! send" of [`Us32::ZERO`] means nothing was sent yet since the link opened (as in C: a send at
//! exactly 0 µs is indistinguishable from none, once in 71 minutes).
//!
//! | Rule | API |
//! |---|---|
//! | min gap since the last accepted send | [`gap_wait_us`] |
//! | send mode 1 (on arrival): pending frame vs keep-alive | [`arrival_wait_us`] |
//! | send mode 0 and the handshake: a fixed cadence that a late tick never shortens | [`tick_due`], [`tick_wait_us`], [`tick_advance`] |
//! | a millisecond hold (back-off, sniff pause) | [`hold_wait_us`] |
//! | the bigger of two waits | [`max_wait_us`] |
//! | the gap after congestion: doubled once per window, halved after a quiet spell | [`Backoff`] |
//! | the INPUT period estimate | [`period_update`] |
//! | arrival alignment: wait for the next INPUT instead of carrying an old frame | [`Align`] |
//!
//! The functions return a wait in microseconds, `0` = go now. The arithmetic is the C arithmetic,
//! wrap for wrap (a gap of `u32::MAX` ms overflows in C and here the same way; the tunables keep
//! every real value far below that), so the differential tests can compare them over random
//! `u32` inputs.

#![deny(clippy::arithmetic_side_effects)]
#![deny(clippy::indexing_slicing)]

use crate::time::{Ms32, Us32};

/// Microseconds from `now` until the min gap since the last accepted send has ended. `0` = a
/// report may go out now (also when nothing was sent yet, or the last send is too old for the
/// 32-bit clock to tell).
pub const fn gap_wait_us(now: Us32, last_send: Us32, gap_ms: u32) -> u32 {
    if last_send.get() == 0 {
        return 0;
    }
    let elapsed = now.wrapping_since(last_send);
    if (elapsed as i32) < 0 {
        return 0; // far in the past (the 32-bit clock wrapped past half its range)
    }
    let gap_us = gap_ms.wrapping_mul(1000);
    if elapsed >= gap_us {
        0
    } else {
        gap_us.wrapping_sub(elapsed)
    }
}

/// Send mode 1 (on arrival): microseconds until the next report may go out.
///
/// - An INPUT frame is waiting (`pending`): when the min gap has ended, which is at once if the
///   gap already ended before the frame arrived (send on arrival), else at the end of the gap.
/// - Nothing is waiting: a keep-alive of the old state, due `max(gap, keepalive)` after the last
///   send, so that a frame arriving just after the gap ends is still sent on arrival instead of
///   the keep-alive taking the slot (with a keep-alive due exactly at the gap's end, mode 1 would
///   be mode 0).
pub const fn arrival_wait_us(
    now: Us32,
    last_send: Us32,
    gap_ms: u32,
    keepalive_ms: u32,
    pending: bool,
) -> u32 {
    let span_ms = if pending || keepalive_ms < gap_ms {
        gap_ms
    } else {
        keepalive_ms
    };
    gap_wait_us(now, last_send, span_ms)
}

/// Send mode 0 and the handshake (fixed cadence): the tick after `prev_tick` is due at
/// `prev_tick + gap`. [`tick_wait_us`] is the time left until then (0 when due), and
/// [`tick_advance`] is the new "previous tick" once it has fired: the due time, or now when the
/// task was late, so that a late tick never makes the next one come sooner than a gap after it.
pub const fn tick_due(prev_tick: Us32, gap_ms: u32) -> Us32 {
    prev_tick.after(gap_ms.wrapping_mul(1000))
}

/// Time left until `due` (0 when due or late).
pub const fn tick_wait_us(due: Us32, now: Us32) -> u32 {
    let left = due.since(now);
    if left > 0 {
        left as u32
    } else {
        0
    }
}

/// The new "previous tick" after the tick due at `due` fired at `now`: `now` when late, else `due`
/// (an early wake-up stays on the grid).
pub const fn tick_advance(due: Us32, now: Us32) -> Us32 {
    if now.since(due) > 0 {
        now
    } else {
        due
    }
}

/// Time left until a millisecond hold (the firmware's `s_hold_until_ms`) ends, 0 when it has.
/// `now_us` is the 64-bit platform time.
pub const fn hold_wait_us(now_us: i64, hold_until: Ms32) -> u32 {
    let now_ms = Ms32::from_micros(now_us);
    let left_ms = hold_until.since(now_ms);
    if left_ms <= 0 {
        return 0;
    }
    (left_ms as u32)
        .wrapping_mul(1000)
        .wrapping_sub((now_us % 1000) as u32)
}

/// The bigger of two waits.
pub const fn max_wait_us(a: u32, b: u32) -> u32 {
    if a > b {
        a
    } else {
        b
    }
}

/// Gap after the stack refused a report: doubled, at most `max_ms`.
pub const fn gap_after_refusal(gap_ms: u32, max_ms: u32) -> u32 {
    if gap_ms >= max_ms {
        return max_ms;
    }
    let doubled = gap_ms.wrapping_mul(2);
    if doubled > max_ms {
        max_ms
    } else {
        doubled
    }
}

/// Gap after a quiet spell: halved, never below `floor_ms` (the configured min gap).
pub const fn gap_after_good_streak(gap_ms: u32, floor_ms: u32) -> u32 {
    let half = gap_ms / 2;
    if half < floor_ms {
        floor_ms
    } else {
        half
    }
}

/// The congestion back-off of the gap.
///
/// Bluedroid refuses every send while the L2CAP channel is congested, so one congestion spell
/// produces a burst of refusals, one per send attempt. The back-off reacts to the spell, not to
/// each refusal:
///
/// - the gap doubles at most once per window: a refusal of a send made before the last doubling,
///   or reported within `window_ms` of it, only counts as "still refused" (no new doubling);
/// - every refusal restarts the quiet timer; the gap halves toward the configured floor after
///   `recover_ms` without a refusal, and again after each further `recover_ms`.
///
/// Times are [`Us32`], the clock of the rest of this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backoff {
    /// Effective gap: floor ..= max, ms.
    pub gap_ms: u32,
    /// When the gap last doubled.
    doubled_at: Option<Us32>,
    /// Last refusal or last halving: the quiet timer starts here.
    quiet_from: Option<Us32>,
}

impl Backoff {
    /// No back-off: the gap is the floor.
    pub const fn new(floor_ms: u32) -> Self {
        Self {
            gap_ms: floor_ms,
            doubled_at: None,
            quiet_from: None,
        }
    }

    /// No back-off: gap = `floor_ms`. Also the reaction to a changed configured gap.
    pub fn reset(&mut self, floor_ms: u32) {
        *self = Self::new(floor_ms);
    }

    /// When the gap last doubled, while a back-off is running.
    pub const fn doubled_at(&self) -> Option<Us32> {
        self.doubled_at
    }

    /// Where the quiet timer started (last refusal or last halving), while a back-off is running.
    pub const fn quiet_from(&self) -> Option<Us32> {
        self.quiet_from
    }

    /// A 0x30 send was refused. `call` is when that send was made, `now` when the refusal was
    /// reported. Returns true when the gap doubled by it. Always restarts the quiet timer.
    pub fn on_refusal(&mut self, call: Us32, now: Us32, max_ms: u32, window_ms: u32) -> bool {
        let mut count = true;
        if let Some(doubled_at) = self.doubled_at {
            let before = call.since(doubled_at) < 0; // made before the last doubling
            let since = now.wrapping_since(doubled_at);
            let inside = since < window_ms.wrapping_mul(1000); // reported within the window
            count = !before && !inside;
        }
        self.quiet_from = Some(now); // any refusal, counted or not, restarts the quiet timer
        if !count || self.gap_ms >= max_ms {
            return false;
        }
        self.gap_ms = gap_after_refusal(self.gap_ms, max_ms);
        self.doubled_at = Some(now);
        true
    }

    /// Call often (every send-task pass). Returns true when the gap halved just now.
    pub fn recover(&mut self, now: Us32, floor_ms: u32, recover_ms: u32) -> bool {
        if self.gap_ms <= floor_ms {
            self.gap_ms = floor_ms;
            self.doubled_at = None; // nothing left to compare against: also keeps the stamp young
            self.quiet_from = None;
            return false;
        }
        let Some(quiet_from) = self.quiet_from else {
            self.quiet_from = Some(now);
            return false;
        };
        if now.wrapping_since(quiet_from) < recover_ms.wrapping_mul(1000) {
            return false;
        }
        self.gap_ms = gap_after_good_streak(self.gap_ms, floor_ms);
        self.quiet_from = Some(now); // the next step needs another quiet spell
        if self.gap_ms <= floor_ms {
            self.doubled_at = None;
            self.quiet_from = None;
        }
        true
    }
}

/// EWMA (1/8) of the INPUT interval: `period_us` is the current estimate (0 = none), `dt_us` the
/// time since the previous INPUT. Samples under 0.5 ms (two frames in one read) or over 20 ms (the
/// pad went quiet) are ignored. Returns the new estimate.
pub const fn period_update(period_us: u32, dt_us: u32) -> u32 {
    if dt_us < 500 || dt_us > 20_000 {
        return period_us;
    }
    if period_us == 0 {
        return dt_us;
    }
    let step = (dt_us as i32).wrapping_sub(period_us as i32) / 8;
    (period_us as i32).wrapping_add(step) as u32
}

/// Arrival alignment.
///
/// With the gap longer than the INPUT period P, the age of the frame a report carries is whatever
/// phase the first send happened to hit, and it stays there (up to P of lag, forever). When a
/// frame is pending, the gap is over, and the frame is already old (`min_age`), the next INPUT is
/// due within `P - age`: waiting for it (at most `max_defer`) sends a frame of age near 0 instead.
/// The cadence is unchanged or slower, never faster than the gap.
///
/// Why the trigger age must be low: after an aligned send the next send is gap-driven, and every
/// cycle adds the timer / wake / build latency (50..150 µs) to the phase, so the age creeps up by
/// that much per report. Correcting only at P/2 (2 ms at 250 Hz) leaves the age sawing between 0
/// and 2 ms (average about 1 ms in the simulation); correcting at about 0.6 ms keeps it under 0.5
/// ms on average for the price of one extra wait of up to P per five or six reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Align {
    /// A deferral for `frame` is running.
    armed: bool,
    /// Arrival time of the frame being deferred for.
    frame: Us32,
    /// Send at the latest then, whatever arrives.
    deadline: Us32,
}

impl Align {
    pub const fn new() -> Self {
        Self {
            armed: false,
            frame: Us32::ZERO,
            deadline: Us32::ZERO,
        }
    }

    /// A deferral is running.
    pub const fn is_armed(&self) -> bool {
        self.armed
    }

    /// The running deferral: the arrival time of its frame and its deadline.
    pub const fn deferral(&self) -> Option<(Us32, Us32)> {
        if self.armed {
            Some((self.frame, self.deadline))
        } else {
            None
        }
    }

    /// Forget the deferral (the send task does it once the report has gone out).
    pub fn disarm(&mut self) {
        self.armed = false;
    }

    /// How long to wait before sending the pending frame that arrived at `arrival`, 0 = send now.
    /// Call only when the gap and any hold have ended. `period_us` is the INPUT period estimate
    /// (0 = unknown: send now). On the first call for a frame it decides and arms the deadline: it
    /// waits when the frame's age `a` is at least `min_age_us` (0 = period/2) and
    /// `period - a <= max_defer_us`, for `min(period - a + settle_us, max_defer_us)`; later calls
    /// for the same frame return the time left, so one frame is never deferred for longer than
    /// that. A newer INPUT frame has a new `arrival`, is fresh, and goes out at once.
    pub fn wait_us(
        &mut self,
        now: Us32,
        arrival: Us32,
        period_us: u32,
        min_age_us: u32,
        max_defer_us: u32,
        settle_us: u32,
    ) -> u32 {
        if self.armed && self.frame == arrival {
            let left = self.deadline.since(now);
            return if left > 0 { left as u32 } else { 0 };
        }
        self.armed = false;
        if period_us == 0 || max_defer_us == 0 {
            return 0;
        }
        let mut age = now.since(arrival);
        if age < 0 {
            age = 0;
        }
        let trigger = if min_age_us != 0 {
            min_age_us
        } else {
            period_us / 2
        };
        if (age as u32) < trigger {
            return 0; // fresh enough: send it
        }
        let rem = (period_us as i32).wrapping_sub(age); // until the next INPUT is due
        if rem > max_defer_us as i32 {
            return 0;
        }
        let mut wait = rem.wrapping_add(settle_us as i32);
        if wait <= 0 {
            return 0; // the next INPUT is already overdue by more than the settle time
        }
        if wait > max_defer_us as i32 {
            wait = max_defer_us as i32;
        }
        self.armed = true;
        self.frame = arrival;
        self.deadline = now.after(wait as u32);
        wait as u32
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects)]
mod tests {
    //! The 47 cases of `firmware/test/test_pace/test_pace.c`, same names without the `test_`
    //! prefix, same inputs, same asserted values. The simulation is the C one, line for line
    //! (same xorshift generator, same 1 µs steps), so it gives the same numbers.

    use super::*;

    fn us(v: u32) -> Us32 {
        Us32::new(v)
    }

    /// `pace_gap_wait_us(now, last, gap)` with plain numbers.
    fn gap(now: u32, last: u32, gap_ms: u32) -> u32 {
        gap_wait_us(us(now), us(last), gap_ms)
    }

    fn arrival(now: u32, last: u32, gap_ms: u32, keepalive_ms: u32, pending: bool) -> u32 {
        arrival_wait_us(us(now), us(last), gap_ms, keepalive_ms, pending)
    }

    fn align(
        st: &mut Align,
        now: u32,
        arrival: u32,
        period: u32,
        min_age: u32,
        max_defer: u32,
        settle: u32,
    ) -> u32 {
        st.wait_us(us(now), us(arrival), period, min_age, max_defer, settle)
    }

    // ---- min gap (send mode 1) ----

    #[test]
    fn gap_wait_counts_down_to_zero() {
        assert_eq!(gap(1_000_000, 1_000_000, 8), 8000); // just sent
        assert_eq!(gap(1_004_000, 1_000_000, 8), 4000); // 4 ms later
        assert_eq!(gap(1_007_999, 1_000_000, 8), 1);
        assert_eq!(gap(1_008_000, 1_000_000, 8), 0); // exactly at the end: go
        assert_eq!(gap(1_050_000, 1_000_000, 8), 0);
    }

    #[test]
    fn gap_wait_nothing_sent_yet_goes_now() {
        assert_eq!(gap(123_456, 0, 8), 0);
    }

    #[test]
    fn gap_wait_survives_clock_wrap() {
        // last send 2 ms before the 32-bit clock wraps, now 3 ms after: 5 ms elapsed of 8
        assert_eq!(gap(3000, 0xFFFF_FFFFu32 - 1999, 8), 3000);
    }

    #[test]
    fn gap_wait_last_send_ahead_of_now_does_not_block() {
        // a last-send stamp slightly ahead of "now" (clock skew between two reads) must not wait for ever
        assert_eq!(gap(1000, 2000, 8), 0);
    }

    #[test]
    fn gap_wait_follows_the_configured_gap() {
        assert_eq!(gap(1_000_000 + 14_000, 1_000_000, 15), 1000);
        assert_eq!(gap(1_000_000 + 14_000, 1_000_000, 8), 0);
        assert_eq!(gap(1_001_000, 1_000_000, 100), 99_000);
    }

    // ---- on arrival: pending frame vs keep-alive ----

    #[test]
    fn arrival_pending_frame_goes_when_gap_ends() {
        // the frame arrived inside the gap: sent when the gap ends
        assert_eq!(arrival(1_004_000, 1_000_000, 8, 15, true), 4000);
        // gap already over: sent at once (on arrival)
        assert_eq!(arrival(1_009_000, 1_000_000, 8, 15, true), 0);
    }

    #[test]
    fn arrival_keepalive_waits_longer_than_the_gap() {
        // no pending frame: a late frame can still be sent on arrival, so the keep-alive is due later
        assert_eq!(arrival(1_008_000, 1_000_000, 8, 15, false), 7000);
        assert_eq!(arrival(1_014_999, 1_000_000, 8, 15, false), 1);
        assert_eq!(arrival(1_015_000, 1_000_000, 8, 15, false), 0);
    }

    #[test]
    fn arrival_keepalive_never_sooner_than_the_gap() {
        // gap above the keep-alive pace: the gap rules
        assert_eq!(arrival(1_015_000, 1_000_000, 20, 15, false), 5000);
        assert_eq!(arrival(1_015_000, 1_000_000, 20, 15, true), 5000);
    }

    #[test]
    fn arrival_first_send_after_connect_is_immediate() {
        assert_eq!(arrival(555, 0, 8, 15, true), 0);
        assert_eq!(arrival(555, 0, 8, 15, false), 0);
    }

    // Defaults of config.h (PROCON_ALIGN_MIN_AGE_US / PROCON_ALIGN_MAX_DEFER_US) and the first proposal.
    const ALIGN_MIN: u32 = 600;
    const ALIGN_MAX: u32 = 3500;

    /// `sim_t` of the C test.
    struct Sim {
        sends: i32,
        /// Longest wait of a carried frame.
        max_wait_us: u32,
        sum_wait_us: u64,
        /// Sends that carried a frame not sent before.
        carried: i32,
        /// Shortest time between two sends (`u32::MAX` with fewer than two).
        min_interval_us: u32,
    }

    impl Sim {
        /// Average age of the carried frames, µs (integer division, as in C).
        fn avg_wait_us(&self) -> u64 {
            self.sum_wait_us / self.carried as u64
        }
    }

    /// `sim_cfg_t` of the C test.
    struct SimCfg {
        /// Nominal INPUT period, frames from t = 3000.
        input_us: u32,
        /// Each arrival is off by a uniform value in ±jitter_us.
        jitter_us: u32,
        /// Latency from an event (INPUT parsed, timer fired) to the send task's decision: wake-up,
        /// timer and report-build time.
        delta_min_us: u32,
        delta_max_us: u32,
        gap_ms: u32,
        /// The previous report went out at this time.
        last0: u32,
        /// Arrival alignment on (PROCON_ALIGN_TO_ARRIVAL).
        align: bool,
        /// PROCON_ALIGN_MIN_AGE_US (0 = period/2).
        min_age_us: u32,
        /// PROCON_ALIGN_MAX_DEFER_US.
        max_defer_us: u32,
    }

    /// The xorshift32 generator of the C test (`rnd()`), seeded with 2463534242 per run.
    struct Rng(u32);

    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }
    }

    fn latency(c: &SimCfg, rng: &mut Rng) -> u32 {
        if c.delta_max_us > c.delta_min_us {
            c.delta_min_us + rng.next() % (c.delta_max_us - c.delta_min_us + 1)
        } else {
            c.delta_min_us
        }
    }

    /// Arrival time of frame k: nominal grid plus jitter, never before the previous arrival.
    fn frame_time(c: &SimCfg, rng: &mut Rng, k: u32, prev: u32) -> u32 {
        let mut t = 3000 + i64::from(k) * i64::from(c.input_us);
        if c.jitter_us != 0 {
            t += i64::from(rng.next() % (2 * c.jitter_us + 1)) - i64::from(c.jitter_us);
        }
        if t <= i64::from(prev) {
            prev + 1
        } else {
            t as u32
        }
    }

    /// The send task's decision loop over 2 s in 1 µs steps, as `bt_hid.c` runs it: an INPUT frame
    /// arriving (parsed at its time, period estimate updated) wakes the task delta later; a wait
    /// ends delta after its deadline (timer + wake-up); on waking it asks `arrival_wait_us`, then
    /// the alignment, and sends when both say 0. Wait = arrival of the newest frame to its send
    /// call.
    fn simulate_cfg(c: &SimCfg) -> Sim {
        let mut r = Sim {
            sends: 0,
            max_wait_us: 0,
            sum_wait_us: 0,
            carried: 0,
            min_interval_us: u32::MAX,
        };
        let mut rng = Rng(2_463_534_242);
        let mut last = c.last0;
        let mut period = 0u32;
        let mut prev_arrival = 0u32;
        let mut have_prev = false;
        let mut newest_arrival = 0u32;
        let mut pending = false;
        let mut k = 0u32;
        let mut next_arrival = frame_time(c, &mut rng, k, 0);
        while next_arrival <= c.last0 {
            // frames before the run starts are not simulated
            k += 1;
            next_arrival = frame_time(c, &mut rng, k, next_arrival);
        }
        let mut has_wake = true;
        let mut wake_at = c.last0 + 1;
        let mut prev_send = 0u32;
        let mut al = Align::new();
        let mut now = c.last0 + 1;
        while now < 2_000_000 {
            if now == next_arrival {
                if have_prev {
                    period = period_update(period, now - prev_arrival);
                }
                prev_arrival = now;
                have_prev = true;
                newest_arrival = now;
                pending = true;
                let wake = now + latency(c, &mut rng);
                if !has_wake || (wake.wrapping_sub(wake_at) as i32) < 0 {
                    has_wake = true;
                    wake_at = wake;
                }
                k += 1;
                next_arrival = frame_time(c, &mut rng, k, now);
            }
            if has_wake && (now.wrapping_sub(wake_at) as i32) >= 0 {
                // (C clears the wake flag here; every path below sets it again, so it is not cleared)
                let mut w = arrival_wait_us(us(now), us(last), c.gap_ms, 15, pending);
                if w == 0 && pending && c.align {
                    w = al.wait_us(
                        us(now),
                        us(newest_arrival),
                        period,
                        c.min_age_us,
                        c.max_defer_us,
                        300,
                    );
                }
                if w > 0 {
                    has_wake = true;
                    wake_at = now + w + latency(c, &mut rng);
                    now += 1;
                    continue;
                }
                al.disarm();
                if pending {
                    let age = now - newest_arrival;
                    r.sum_wait_us += u64::from(age);
                    r.carried += 1;
                    if age > r.max_wait_us {
                        r.max_wait_us = age;
                    }
                }
                if prev_send != 0 && now - prev_send < r.min_interval_us {
                    r.min_interval_us = now - prev_send;
                }
                prev_send = now;
                pending = false;
                last = now;
                r.sends += 1;
                has_wake = true; // the loop looks again: next wait
                wake_at = now + 1;
            }
            now += 1;
        }
        r
    }

    /// No latency, no jitter, no alignment: the exact model of the first tests.
    fn simulate(input_us: u32, gap_ms: u32, last0: u32) -> Sim {
        simulate_cfg(&SimCfg {
            input_us,
            jitter_us: 0,
            delta_min_us: 0,
            delta_max_us: 0,
            gap_ms,
            last0,
            align: false,
            min_age_us: 0,
            max_defer_us: 0,
        })
    }

    #[test]
    fn simulation_250hz_gap8_sends_every_8ms_and_waits_at_most_one_input_period() {
        // The previous report went out at 1000: the gap ends at 9000, when the newest frame is the one
        // from 7000 (2 ms old). The cadence then stays on that phase.
        let s = simulate(4000, 8, 1000);
        assert!(s.sends >= 248 && s.sends <= 250); // one send per 8 ms (a keep-alive never fires)
        assert_eq!(s.sends, s.carried); // every send carries a pending frame
        assert_eq!(s.max_wait_us, 2000); // the cadence stays on this phase
        assert!(s.max_wait_us <= 4000);
    }

    #[test]
    fn simulation_gap_below_the_input_period_sends_every_frame_on_arrival() {
        // gap 3 ms, frames every 4 ms: after the first report every frame goes out the moment it arrives
        let s = simulate(4000, 3, 1000);
        assert!(s.sends >= 497 && s.sends <= 500);
        assert_eq!(s.sends, s.carried);
        assert_eq!(s.max_wait_us, 1000); // only the first one waited (for the gap)
        assert_eq!(s.sum_wait_us, 1000);
    }

    #[test]
    fn simulation_quiet_pad_gets_keepalives_at_15ms() {
        // no frame for the whole run (period beyond the run): keep-alives only, one per 15 ms
        let s = simulate(4_000_000, 8, 1000);
        assert!(s.sends >= 132 && s.sends <= 134); // 2 s / 15 ms
    }

    // ---- arrival alignment ----

    #[test]
    fn period_update_converges_and_ignores_outliers() {
        assert_eq!(period_update(0, 4000), 4000); // first sample
        let mut p = 4000;
        for _ in 0..40 {
            p = period_update(p, 4100);
        }
        assert!((4090..=4100).contains(&p));
        assert_eq!(period_update(4000, 300), 4000); // two frames in one read
        assert_eq!(period_update(4000, 499), 4000);
        assert_eq!(period_update(4000, 20_001), 4000); // the pad went quiet
        assert_eq!(period_update(4000, 4000), 4000);
        assert_eq!(period_update(0, 300), 0); // still unknown
        assert_eq!(period_update(4000, 3000), 3875); // 1/8 of the step
    }

    #[test]
    fn align_waits_for_the_next_input_when_the_frame_is_half_a_period_old() {
        let mut st = Align::new();
        // P 4000, frame 2000 old: next INPUT in 2000, +300 settle, capped at 2000
        assert_eq!(align(&mut st, 9000, 7000, 4000, 0, 2000, 300), 2000);
        assert!(st.is_armed());
        // frame 2500 old: 1500 left + 300
        let mut st2 = Align::new();
        assert_eq!(align(&mut st2, 9500, 7000, 4000, 0, 2000, 300), 1800);
        // frame 3600 old: 400 + 300
        let mut st3 = Align::new();
        assert_eq!(align(&mut st3, 10_600, 7000, 4000, 0, 2000, 300), 700);
    }

    #[test]
    fn align_sends_a_fresh_frame_at_once() {
        let mut st = Align::new();
        assert_eq!(align(&mut st, 7100, 7000, 4000, 0, 2000, 300), 0); // 100 old
        assert_eq!(align(&mut st, 8999, 7000, 4000, 0, 2000, 300), 0); // just under P/2
        assert!(!st.is_armed());
    }

    #[test]
    fn align_does_not_wait_when_the_next_input_is_too_far() {
        let mut st = Align::new();
        // P 10 ms (a slow pad), frame 5 ms old: next one in 5 ms > max defer 2 ms: send
        assert_eq!(align(&mut st, 12_000, 7000, 10_000, 0, 2000, 300), 0);
        // but 8 ms old: 2 ms left, wait
        assert_eq!(align(&mut st, 15_000, 7000, 10_000, 0, 2000, 300), 2000);
    }

    #[test]
    fn align_unknown_period_or_zero_max_defer_never_waits() {
        let mut st = Align::new();
        assert_eq!(align(&mut st, 9000, 7000, 0, 0, 2000, 300), 0);
        assert_eq!(align(&mut st, 9000, 7000, 4000, 0, 0, 300), 0);
    }

    #[test]
    fn align_overdue_input_sends_the_pending_frame() {
        let mut st = Align::new();
        // the frame is 4400 old (P 4000): the next INPUT is 400 overdue, more than the 300 settle
        assert_eq!(align(&mut st, 11_400, 7000, 4000, 0, 2000, 300), 0);
        // 4100 old: 100 overdue: still within the settle margin, wait 200
        assert_eq!(align(&mut st, 11_100, 7000, 4000, 0, 2000, 300), 200);
    }

    #[test]
    fn align_deadline_is_fixed_per_frame_and_a_new_frame_resets_it() {
        let mut st = Align::new();
        assert_eq!(align(&mut st, 9000, 7000, 4000, 0, 2000, 300), 2000); // deadline 11000
        assert_eq!(align(&mut st, 9500, 7000, 4000, 0, 2000, 300), 1500);
        assert_eq!(align(&mut st, 10_999, 7000, 4000, 0, 2000, 300), 1);
        // no INPUT came: the deadline sends the pending frame (no new wait is armed for it)
        assert_eq!(align(&mut st, 11_000, 7000, 4000, 0, 2000, 300), 0);
        assert_eq!(align(&mut st, 11_500, 7000, 4000, 0, 2000, 300), 0);
        // a newer frame is a new decision: fresh, sent at once
        assert_eq!(align(&mut st, 11_100, 11_050, 4000, 0, 2000, 300), 0);
    }

    #[test]
    fn align_survives_clock_wrap() {
        let mut st = Align::new();
        let arrival = 0u32.wrapping_sub(1000); // 1 ms before the 32-bit wrap
                                               // now is 1000 after the wrap: the frame is 2000 old
        assert_eq!(align(&mut st, 1000, arrival, 4000, 0, 2000, 300), 2000);
        assert_eq!(align(&mut st, 2500, arrival, 4000, 0, 2000, 300), 500);
        assert_eq!(align(&mut st, 3000, arrival, 4000, 0, 2000, 300), 0);
    }

    #[test]
    fn simulation_without_alignment_keeps_the_phase_lock() {
        // the problem alignment solves: gap 8, pad 4 ms: every report carries a frame ~2 ms old
        let s = simulate_cfg(&SimCfg {
            input_us: 4000,
            jitter_us: 200,
            delta_min_us: 50,
            delta_max_us: 150,
            gap_ms: 8,
            last0: 1000,
            align: false,
            min_age_us: 0,
            max_defer_us: 0,
        });
        assert!(s.carried > 200);
        assert!(s.avg_wait_us() > 1000);
    }

    #[test]
    fn align_min_age_sets_the_trigger() {
        let mut st = Align::new();
        // min age 600, P 4000: a 500 us old frame goes at once
        assert_eq!(align(&mut st, 7500, 7000, 4000, 600, 3500, 300), 0);
        // a 700 us old frame waits for the next INPUT: 3300 + 300 settle, capped at 3500
        assert_eq!(align(&mut st, 7700, 7000, 4000, 600, 3500, 300), 3500);
        // a 1000 us old frame: 3000 + 300
        let mut st2 = Align::new();
        assert_eq!(align(&mut st2, 8000, 7000, 4000, 600, 3500, 300), 3300);
        // with a max defer below period - age the alignment does not start (the 2 ms of the first proposal)
        let mut st3 = Align::new();
        assert_eq!(align(&mut st3, 8000, 7000, 4000, 600, 2000, 300), 0);
    }

    #[test]
    fn simulation_the_first_proposal_leaves_a_sawtooth_of_about_a_millisecond() {
        // trigger at P/2 and a 2 ms defer: the phase creeps up by the timer / wake latency per report
        // until it is pulled back at 2 ms, so the age averages about 1 ms (why config.h has other defaults)
        let s = simulate_cfg(&SimCfg {
            input_us: 4000,
            jitter_us: 200,
            delta_min_us: 50,
            delta_max_us: 150,
            gap_ms: 8,
            last0: 1000,
            align: true,
            min_age_us: 0,
            max_defer_us: 2000,
        });
        let avg = s.avg_wait_us();
        assert!(avg > 600 && avg < 1500);
        assert!(s.min_interval_us >= 8000);
    }

    /// The jittered pad of the C tests with the shipped alignment defaults.
    fn aligned(jitter_us: u32, gap_ms: u32, last0: u32) -> Sim {
        simulate_cfg(&SimCfg {
            input_us: 4000,
            jitter_us,
            delta_min_us: 50,
            delta_max_us: 150,
            gap_ms,
            last0,
            align: true,
            min_age_us: ALIGN_MIN,
            max_defer_us: ALIGN_MAX,
        })
    }

    #[test]
    fn simulation_alignment_keeps_the_carried_age_under_half_a_ms() {
        // gap 8 ms, pad 4 ms with +-200 us jitter, 50..150 us of timer/wake/build latency
        let s = aligned(200, 8, 1000);
        assert!(s.carried > 200);
        assert!(s.avg_wait_us() < 500);
        assert!(s.min_interval_us >= 8000); // never faster than the min gap
        assert!(s.sends >= 200); // and not much slower than 125/s either
    }

    #[test]
    fn simulation_alignment_is_independent_of_the_starting_phase() {
        for start in [1000u32, 1700, 2400, 3100, 3900] {
            let s = aligned(200, 8, start);
            assert!(s.carried > 200);
            assert!(s.avg_wait_us() < 500);
            assert!(s.min_interval_us >= 8000);
        }
    }

    #[test]
    fn simulation_alignment_without_jitter_sits_at_the_latency() {
        let s = simulate_cfg(&SimCfg {
            input_us: 4000,
            jitter_us: 0,
            delta_min_us: 100,
            delta_max_us: 100,
            gap_ms: 8,
            last0: 1000,
            align: true,
            min_age_us: ALIGN_MIN,
            max_defer_us: ALIGN_MAX,
        });
        assert!(s.avg_wait_us() <= 150);
        assert!(s.min_interval_us >= 8000);
    }

    #[test]
    fn simulation_alignment_with_other_gaps_never_breaks_the_gap() {
        for gap_ms in [4u32, 6, 8, 9, 12, 15] {
            let s = aligned(200, gap_ms, 1000);
            assert!(s.min_interval_us >= gap_ms * 1000);
            assert!(s.max_wait_us <= 5000);
        }
    }

    #[test]
    fn simulation_alignment_quiet_pad_still_gets_the_keepalive_pace() {
        // one frame, then nothing: the alignment must not delay or add sends
        let s = simulate_cfg(&SimCfg {
            input_us: 4_000_000,
            jitter_us: 0,
            delta_min_us: 100,
            delta_max_us: 100,
            gap_ms: 8,
            last0: 1000,
            align: true,
            min_age_us: ALIGN_MIN,
            max_defer_us: ALIGN_MAX,
        });
        assert!(s.sends >= 131 && s.sends <= 134);
        assert!(s.min_interval_us >= 8000);
    }

    // ---- fixed cadence (mode 0, handshake) ----

    #[test]
    fn tick_due_and_wait() {
        let due = tick_due(us(1_000_000), 8);
        assert_eq!(due, us(1_008_000));
        assert_eq!(tick_wait_us(due, us(1_000_000)), 8000);
        assert_eq!(tick_wait_us(due, us(1_005_500)), 2500);
        assert_eq!(tick_wait_us(due, us(1_008_000)), 0);
        assert_eq!(tick_wait_us(due, us(1_020_000)), 0); // late
    }

    #[test]
    fn tick_advance_keeps_the_grid_unless_late() {
        assert_eq!(tick_advance(us(1_008_000), us(1_008_000)), us(1_008_000));
        assert_eq!(tick_advance(us(1_008_000), us(1_007_000)), us(1_008_000)); // early wake-up: stay on the grid
        assert_eq!(tick_advance(us(1_008_000), us(1_030_000)), us(1_030_000)); // late: restart from now, no burst
    }

    #[test]
    fn tick_survives_clock_wrap() {
        let prev = us(0u32.wrapping_sub(4000)); // 4 ms before the 32-bit clock wraps
        let due = tick_due(prev, 8);
        assert_eq!(due, us(4000)); // 4 ms after the wrap
        assert_eq!(tick_wait_us(due, us(0)), 4000);
        assert_eq!(tick_wait_us(due, prev), 8000); // a whole gap before the wrap
        assert_eq!(tick_wait_us(due, us(4000)), 0);
    }

    // ---- hold (back-off, sniff pause) ----

    #[test]
    fn hold_wait() {
        let hold = |now_us: i64, until: u32| hold_wait_us(now_us, Ms32::new(until));
        assert_eq!(hold(5_000_500, 5000), 0); // hold ended
        assert_eq!(hold(5_000_000, 5000), 0); // ends exactly now
        assert_eq!(hold(5_000_000, 5045), 45_000);
        assert_eq!(hold(5_000_500, 5045), 44_500); // sub-millisecond part counted
        assert_eq!(hold(5_000_000, 0), 0); // never held
    }

    #[test]
    fn hold_wait_survives_ms_wrap() {
        // now_ms 0xFFFFFFF0 + 100 wraps; the deadline is 0x00000054
        let now_us = 0xFFFF_FFF0i64 * 1000;
        assert_eq!(
            hold_wait_us(now_us, Ms32::new(0xFFFF_FFF0u32.wrapping_add(100))),
            100_000
        );
    }

    #[test]
    fn max_wait() {
        assert_eq!(max_wait_us(5, 3), 5);
        assert_eq!(max_wait_us(3, 5), 5);
        assert_eq!(max_wait_us(0, 0), 0);
    }

    // ---- back-off of the gap ----

    #[test]
    fn gap_doubles_after_refusal_up_to_the_ceiling() {
        assert_eq!(gap_after_refusal(8, 100), 16);
        assert_eq!(gap_after_refusal(16, 100), 32);
        assert_eq!(gap_after_refusal(32, 100), 64);
        assert_eq!(gap_after_refusal(64, 100), 100);
        assert_eq!(gap_after_refusal(100, 100), 100);
        assert_eq!(gap_after_refusal(150, 100), 100);
    }

    #[test]
    fn gap_halves_after_good_streak_down_to_the_floor() {
        assert_eq!(gap_after_good_streak(100, 8), 50);
        assert_eq!(gap_after_good_streak(32, 8), 16);
        assert_eq!(gap_after_good_streak(16, 8), 8);
        assert_eq!(gap_after_good_streak(10, 8), 8); // 5 < floor
        assert_eq!(gap_after_good_streak(20, 12), 12);
    }

    // ---- congestion back-off state machine (config.h: window 200 ms, recovery 400 ms) ----

    const WINDOW_MS: u32 = 200;
    const RECOVER_MS: u32 = 400;
    const MAXGAP_MS: u32 = 100;

    /// `MS(x)` of the C test: milliseconds as a 32-bit microsecond count.
    const fn ms(x: u32) -> u32 {
        x * 1000
    }

    fn refusal(b: &mut Backoff, call: u32, now: u32) -> bool {
        b.on_refusal(us(call), us(now), MAXGAP_MS, WINDOW_MS)
    }

    fn recover(b: &mut Backoff, now: u32, floor: u32) -> bool {
        b.recover(us(now), floor, RECOVER_MS)
    }

    #[test]
    fn backoff_first_refusal_doubles_once() {
        let mut b = Backoff::new(8);
        assert_eq!(b.gap_ms, 8);
        assert!(refusal(&mut b, ms(1000) - 500, ms(1000)));
        assert_eq!(b.gap_ms, 16);
    }

    #[test]
    fn backoff_150ms_congestion_burst_doubles_at_most_once() {
        // The stack refuses everything for 150 ms. Sends are tried as often as the current gap and the
        // 45 ms hold allow; model the worst case, one attempt every 8 ms regardless, each reported 1 ms
        // after the call.
        let mut b = Backoff::new(8);
        let mut doublings = 0;
        let t0 = ms(5000);
        let mut t = 0;
        while t < ms(150) {
            if refusal(&mut b, t0 + t, t0 + t + 1000) {
                doublings += 1;
            }
            t += ms(8);
        }
        assert_eq!(doublings, 1);
        assert_eq!(b.gap_ms, 16);
    }

    #[test]
    fn backoff_150ms_burst_with_the_45ms_hold_doubles_once() {
        let mut b = Backoff::new(8);
        let mut doublings = 0;
        let t0 = ms(5000);
        let mut t = 0;
        while t <= ms(150) {
            // refused at 0, 45, 90, 135 ms
            if refusal(&mut b, t0 + t, t0 + t + 500) {
                doublings += 1;
            }
            t += ms(45);
        }
        assert_eq!(doublings, 1);
        assert_eq!(b.gap_ms, 16);
    }

    #[test]
    fn backoff_refusal_of_a_send_made_before_the_doubling_is_ignored() {
        let mut b = Backoff::new(8);
        let t = ms(1000);
        assert!(refusal(&mut b, t, t + 100)); // doubles at t+100
                                              // well past the window, but the send was made before the doubling (an old, slow event)
        assert!(!refusal(&mut b, t + 50, t + 100 + ms(300)));
        assert_eq!(b.gap_ms, 16);
        // a send made after it and reported after the window does count
        assert!(refusal(&mut b, t + 100 + ms(250), t + 100 + ms(251)));
        assert_eq!(b.gap_ms, 32);
    }

    #[test]
    fn backoff_refusal_inside_the_window_is_ignored_even_for_a_later_send() {
        let mut b = Backoff::new(8);
        let t = ms(1000);
        assert!(refusal(&mut b, t, t + 100));
        assert!(!refusal(&mut b, t + ms(60), t + ms(61)));
        assert!(!refusal(&mut b, t + ms(150), t + ms(199)));
        assert_eq!(b.gap_ms, 16);
    }

    #[test]
    fn backoff_lasting_congestion_still_backs_off_further_up_to_the_ceiling() {
        let mut b = Backoff::new(8);
        let t0 = ms(10_000);
        let mut last_gap = 8;
        let mut t = 0;
        while t < ms(3000) {
            // refused for 3 s
            refusal(&mut b, t0 + t, t0 + t + 500);
            assert!(b.gap_ms >= last_gap);
            last_gap = b.gap_ms;
            t += ms(45);
        }
        assert_eq!(b.gap_ms, MAXGAP_MS);
    }

    #[test]
    fn backoff_recovers_by_time_within_a_second_after_a_150ms_burst() {
        let mut b = Backoff::new(8);
        let t0 = ms(5000);
        let mut last_refusal = t0;
        let mut t = 0;
        while t < ms(150) {
            refusal(&mut b, t0 + t, t0 + t + 1000);
            last_refusal = t0 + t + 1000;
            t += ms(8);
        }
        assert_eq!(b.gap_ms, 16);
        // the send task looks every few ms; find when the gap is back
        let mut back_at = 0;
        let mut t = last_refusal;
        while t < last_refusal + ms(2000) {
            recover(&mut b, t, 8);
            if b.gap_ms == 8 {
                back_at = t - last_refusal;
                break;
            }
            t += ms(5);
        }
        assert!(back_at >= ms(400)); // not before the quiet time
        assert!(back_at <= ms(1000)); // well within a second (it is ~400 ms)
    }

    #[test]
    fn backoff_recovery_halves_step_by_step_and_stops_at_the_floor() {
        let mut b = Backoff::new(8);
        let t = ms(2000);
        b.gap_ms = 64;
        b.doubled_at = Some(us(t));
        b.quiet_from = Some(us(t));
        assert!(!recover(&mut b, t + ms(399), 8));
        assert_eq!(b.gap_ms, 64);
        assert!(recover(&mut b, t + ms(400), 8));
        assert_eq!(b.gap_ms, 32);
        assert!(!recover(&mut b, t + ms(799), 8)); // next step needs its own quiet spell
        assert!(recover(&mut b, t + ms(800), 8));
        assert_eq!(b.gap_ms, 16);
        assert!(recover(&mut b, t + ms(1200), 8));
        assert_eq!(b.gap_ms, 8);
        assert!(!recover(&mut b, t + ms(5000), 8)); // at the floor: nothing to do
        assert_eq!(b.gap_ms, 8);
    }

    #[test]
    fn backoff_every_refusal_restarts_the_quiet_timer() {
        let mut b = Backoff::new(8);
        let t = ms(1000);
        refusal(&mut b, t, t);
        assert_eq!(b.gap_ms, 16);
        // an ignored refusal 150 ms later still counts as "not quiet"
        assert!(!refusal(&mut b, t + ms(140), t + ms(150)));
        assert!(!recover(&mut b, t + ms(150) + ms(399), 8));
        assert_eq!(b.gap_ms, 16);
        assert!(recover(&mut b, t + ms(150) + ms(400), 8));
        assert_eq!(b.gap_ms, 8);
    }

    #[test]
    fn backoff_follows_a_raised_floor_and_resets() {
        let mut b = Backoff::new(8);
        refusal(&mut b, ms(1), ms(1));
        assert_eq!(b.gap_ms, 16);
        b.reset(12); // CONFIG key 0x01 changed the configured gap
        assert_eq!(b.gap_ms, 12);
        assert!(refusal(&mut b, ms(2), ms(2))); // no stale window
        assert_eq!(b.gap_ms, 24);
        // recovery never goes below the floor: 24 -> 12, not 12 or below
        assert!(recover(&mut b, ms(2) + ms(400), 12));
        assert_eq!(b.gap_ms, 12);
    }

    #[test]
    fn backoff_survives_clock_wrap() {
        let mut b = Backoff::new(8);
        let t = 0u32.wrapping_sub(ms(50)); // 50 ms before the 32-bit us clock wraps
        assert!(refusal(&mut b, t, t));
        assert!(!refusal(
            &mut b,
            t.wrapping_add(ms(60)),
            t.wrapping_add(ms(100))
        )); // after the wrap, in window
        assert_eq!(b.gap_ms, 16);
        assert!(!recover(&mut b, t.wrapping_add(ms(100) + ms(399)), 8));
        assert!(recover(&mut b, t.wrapping_add(ms(100) + ms(400)), 8));
        assert_eq!(b.gap_ms, 8);
    }

    // ---- new in the port ----

    /// The numbers of firmware/README.md ("Arrival alignment"), which `test_pace.c` only bounds.
    /// They belong to the C test's setup: gap 8 ms, 4 ms pad frames, 50..150 µs of latency, the
    /// 2 s run. Average carried age about 0.35 ms with ±200 µs of jitter (2.0 ms without
    /// alignment), about 0.75 ms with ±400 µs, the shortest interval exactly the gap. The README's
    /// "229 reports per second instead of 246" is the number of sends in that 2 s run (aligned,
    /// unaligned), that is 114 and 123 a second.
    #[test]
    fn simulation_reproduces_the_documented_numbers() {
        let s = aligned(200, 8, 1000);
        let avg = s.avg_wait_us();
        assert!((300..=400).contains(&avg), "avg {avg} us at +-200 us");
        assert_eq!(s.min_interval_us, 8000, "the shortest interval is the gap");
        assert_eq!(s.sends, 229);

        let s = aligned(400, 8, 1000);
        let avg = s.avg_wait_us();
        assert!((700..=800).contains(&avg), "avg {avg} us at +-400 us");
        assert!(s.min_interval_us >= 8000);

        let plain = simulate_cfg(&SimCfg {
            input_us: 4000,
            jitter_us: 200,
            delta_min_us: 50,
            delta_max_us: 150,
            gap_ms: 8,
            last0: 1000,
            align: false,
            min_age_us: 0,
            max_defer_us: 0,
        });
        let avg = plain.avg_wait_us();
        assert!((1900..=2100).contains(&avg), "avg {avg} us unaligned");
        assert_eq!(plain.sends, 246);
    }

    #[test]
    fn the_equal_clock_boundaries_are_inclusive() {
        // a gap that ends exactly now is over; a send stamped exactly now has the whole gap left
        assert_eq!(gap(5000, 1000, 4), 0);
        assert_eq!(gap(5000, 5000, 4), 4000);
        // an equal clock is "not late" for a tick and "not overdue" for a hold
        assert_eq!(tick_advance(us(7), us(7)), us(7));
        assert_eq!(tick_wait_us(us(7), us(7)), 0);
        assert_eq!(hold_wait_us(7000, Ms32::new(7)), 0);
        // a refusal reported exactly at the window's end counts, one microsecond earlier does not
        let mut b = Backoff::new(8);
        assert!(refusal(&mut b, 1, 1));
        assert!(!refusal(&mut b, 2, 1 + ms(WINDOW_MS) - 1));
        assert!(refusal(&mut b, 3, 1 + ms(WINDOW_MS)));
        assert_eq!(b.gap_ms, 32);
        // a send made at the very instant of the doubling is not "before" it
        let mut b = Backoff::new(8);
        assert!(refusal(&mut b, 100, 100));
        assert!(refusal(&mut b, 100, 100 + ms(WINDOW_MS)));
        assert_eq!(b.gap_ms, 32);
        // recovery needs the full quiet time: one microsecond short does nothing
        let mut b = Backoff::new(8);
        refusal(&mut b, 1, 1);
        assert!(!b.recover(us(1 + ms(RECOVER_MS) - 1), 8, RECOVER_MS));
        assert!(b.recover(us(1 + ms(RECOVER_MS)), 8, RECOVER_MS));
        // the alignment trigger: an age equal to min age waits, one below does not
        let mut st = Align::new();
        assert_eq!(align(&mut st, 7599, 7000, 4000, 600, 3500, 300), 0);
        assert_eq!(align(&mut st, 7600, 7000, 4000, 600, 3500, 300), 3500);
        // a deferral that needs exactly max defer is allowed, one more is not
        let mut st = Align::new();
        assert_eq!(align(&mut st, 8500, 7000, 4000, 600, 2500, 0), 2500);
        let mut st = Align::new();
        assert_eq!(align(&mut st, 8499, 7000, 4000, 600, 2500, 0), 0);
        assert!(!st.is_armed());
    }

    #[test]
    fn extreme_inputs_wrap_like_c_and_never_panic() {
        // gap_ms * 1000 wraps in C: 0xFFFFFFFF * 1000 = 0xFFFFFC18 (mod 2^32); 999 us have passed
        assert_eq!(gap(1000, 1, u32::MAX), 0xFFFF_F831);
        assert_eq!(gap(u32::MAX, 1, 8), 0); // a stamp "ahead" by more than half the range
        assert_eq!(gap_after_refusal(0x8000_0000, u32::MAX), 0); // gap * 2 wraps to 0 in C too
                                                                 // (20000 - (int32)0xFFFFFFFF) / 8 = 20001 / 8 = 2500; -1 + 2500 = 2499
        assert_eq!(period_update(u32::MAX, 20_000), 2499);
        assert_eq!(max_wait_us(u32::MAX, 0), u32::MAX);
        // rem = -1 - 10 = -11, wait = -11 + -1 <= 0: send
        let mut st = Align::new();
        assert_eq!(align(&mut st, 10, 0, u32::MAX, 1, u32::MAX, u32::MAX), 0);
        let mut b = Backoff::new(u32::MAX);
        assert!(!b.on_refusal(us(0), us(u32::MAX), u32::MAX, u32::MAX));
        assert!(!b.recover(us(0), 0, u32::MAX));
        let _ = hold_wait_us(i64::MIN, Ms32::new(u32::MAX));
        let _ = hold_wait_us(i64::MAX, Ms32::new(0));
    }
}
