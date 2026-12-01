//! INPUT frames from the PC: the slot, its freshness and the wake-up on a button (F19, F20, F21).

use crate::hal::Platform;
use crate::pace::period_update;
use crate::report::ProInput;
use crate::time::Us32;

use super::{Bridge, INPUT_TIMEOUT_MS};

/// Which INPUT frame a snapshot carries, for the wait statistic (`input_ref_t`).
#[derive(Clone, Copy)]
pub(crate) struct InputRef {
    pub arrival_us: i64,
    /// The first report to carry this frame.
    pub unsent: bool,
}

impl<P: Platform> Bridge<P> {
    /// An INPUT frame was parsed (link RX task). Stores and time-stamps it; the consumer is woken by
    /// [`on_input_end`](Self::on_input_end) after every frame of the read was handled. A frame still
    /// waiting for a report is superseded (no wait sample). While asleep, a button wakes the firmware
    /// (F20): any bit except the charging-grip bit 0x80 and the unused 0x40 of the shared byte.
    pub fn on_input(&self, payload: &[u8; 45]) {
        let t = self.platform.micros(); // the frame's last byte was just parsed
        self.input.with(|s| {
            if s.valid {
                s.period_us = period_update(s.period_us, t.wrapping_sub(s.arrival_us) as u32);
            }
            s.payload = *payload;
            s.arrival_us = t;
            s.valid = true;
            s.unsent = true;
        });
        self.counters.with(|c| c.stats.on_input());

        // The PC is back while in standby: the manager leaves it (once, not per frame).
        if self.f.standby.get() && !self.f.standby_woken.get() {
            self.f.standby_woken.set(true);
            self.platform.wake_mgr();
        }

        // A real Pro Controller wakes on a button press.
        let [right, shared, left, ..] = *payload;
        if self.f.asleep.get() && (right | (shared & 0x3F) | left) != 0 {
            self.f.wake_req.set(true);
            self.platform.wake_mgr();
        }
    }

    /// Once after a serial read in which at least one INPUT frame was passed to
    /// [`on_input`](Self::on_input) (a PING of that read has been answered): wakes the send task.
    pub fn on_input_end(&self) {
        self.platform.wake_send();
    }

    /// The newest INPUT frame is not carried by a report yet: `(pending, arrival, period)`
    /// (`input_pending_info`).
    pub(crate) fn input_pending_info(&self) -> (bool, Us32, u32) {
        self.input.with(|s| {
            (
                s.valid && s.unsent,
                Us32::from_micros(s.arrival_us),
                s.period_us,
            )
        })
    }

    /// The latest input, or neutral when none arrived for [`INPUT_TIMEOUT_MS`]. With `claim`, a fresh
    /// frame counts as carried by a report from now on (see
    /// [`input_unsent_restore`](Self::input_unsent_restore)). Returns whether the input was fresh.
    pub(crate) fn input_snapshot(&self, claim: bool) -> (ProInput, bool, InputRef) {
        let now = self.platform.micros();
        let timeout_us = i64::from(INPUT_TIMEOUT_MS) * 1000;
        let (payload, fresh, r) = self.input.with(|s| {
            let fresh = s.valid && now.wrapping_sub(s.arrival_us) < timeout_us;
            let mut r = InputRef {
                arrival_us: s.arrival_us,
                unsent: false,
            };
            if fresh && claim {
                r.unsent = s.unsent;
                s.unsent = false;
            }
            (s.payload, fresh, r)
        });
        let input = if fresh {
            ProInput::from_payload(&payload)
        } else {
            ProInput::neutral()
        };
        (input, fresh, r)
    }

    /// The report did not go out: the frame is still waiting for its first one.
    pub(crate) fn input_unsent_restore(&self, r: &InputRef) {
        self.input.with(|s| {
            if r.unsent && s.arrival_us == r.arrival_us {
                s.unsent = true;
            }
        });
    }

    /// About 5 ms per tick (`esp_timer / 5000`): byte 0 of every report.
    pub(crate) fn timer_byte(&self) -> u8 {
        (self.platform.micros() / 5000) as u8
    }
}
