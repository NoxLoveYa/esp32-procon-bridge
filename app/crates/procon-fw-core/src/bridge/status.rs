//! The status task (`status_task`): STATUS, STATS and the link-mode line, once a second (F17, F18, F63).

use crate::hal::Platform;

use super::{Bridge, STATE_HANDSHAKE, STATE_STREAMING};

impl<P: Platform> Bridge<P> {
    /// One pass of the status task. Call it every 1000 ms, after the delay (also while Bluetooth is not
    /// up: a failed start keeps pushing STATUS idle, F06). Pushes STATUS; in states 3 and 4 also STATS;
    /// and logs the link power mode once, when the number of sniff entries changed.
    pub fn status_tick(&self) {
        let f = &self.f;
        self.status_push();
        let state = f.state.get();
        if state == STATE_HANDSHAKE || state == STATE_STREAMING {
            self.push_stats();
        }
        // Link power mode: one line per second, and only when the number of sniff entries changed.
        let entries = f.sniff_entries.get();
        let logged = f.sniff_entries_logged.get();
        if entries != logged {
            let added = entries.wrapping_sub(logged);
            let interval = f.sniff_interval.get();
            let ms100 = interval.wrapping_mul(125) / 2; // 0.625 ms per slot, in 1/100 ms
            f.sniff_entries_logged.set(entries);
            let forced = f.sniff_forced.get();
            if interval != 0 {
                log!(
                    self,
                    "link mode: {} sniff entries (+{}), now sniff {} slots ({}.{:02} ms){}",
                    entries,
                    added,
                    interval,
                    ms100 / 100,
                    ms100 % 100,
                    if forced {
                        ", entered although sniff is cleared on this link: the Switch forced it"
                    } else {
                        ""
                    }
                );
            } else {
                log!(
                    self,
                    "link mode: {} sniff entries (+{}), now active{}",
                    entries,
                    added,
                    if forced {
                        ", sniff entered although cleared on this link: the Switch forced it"
                    } else {
                        ""
                    }
                );
            }
        }
    }
}
