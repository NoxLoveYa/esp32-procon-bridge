//! Non-blocking pairing (design section 7.3), port of `Bridge._pair` and `_wait_first_status` in
//! the Python bridge. The supervisor owns one [`Pairing`] and calls [`Pairing::poll`] on every tick with
//! the latest STATUS; the returned [`PairAction`]s are the frames to write (through the input thread's
//! control ring, never from the supervisor thread).
//!
//! Flow, with the Python timeouts:
//! 1. wait for the first STATUS, asking with COMMAND 0x02 every 500 ms, at most 10 s ([`STATUS_TIMEOUT`]);
//! 2. remember the STATUS count, send COMMAND 0x01 every 500 ms ([`PAIR_RESEND`]) until a STATUS
//!    *received after the command* shows state 1, at most 10 s ([`PAIR_TIMEOUT`]) - a STATUS that was
//!    already in flight (or the periodic one of a board that was discoverable anyway) is not a
//!    confirmation of the command;
//! 3. follow the board: state 2/3 = connecting, 4 = done, 0 = it left pairing mode.
//!
//! Python's `pair_pending` ("Will retry if the serial link reconnects") is the `retry` flag: with it, a
//! pairing that failed or lost its link starts again when the next link answers. The app leaves it off
//! (pairing is a click); `headless --pair` switches it on.

use procon_protocol::{status_name, STATE_PAIRING, STATE_STREAMING};
use serde::Serialize;

use crate::io::StatusSnapshot;
use crate::state::PairingView;

/// Wait this long for the first STATUS frame (Python `PAIR_STATUS_TIMEOUT`).
pub const STATUS_TIMEOUT: f64 = 10.0;
/// And this long for STATUS to show "pairing" (Python `PAIR_TIMEOUT`).
pub const PAIR_TIMEOUT: f64 = 10.0;
/// COMMAND 0x01 / 0x02 repeat interval (Python `PAIR_RESEND`).
pub const PAIR_RESEND: f64 = 0.5;

/// `BridgeState.pairing.step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PairStep {
    Idle,
    /// Waiting for the ESP32 (first STATUS, or the command to be acknowledged).
    Asking,
    /// The ESP32 is in pairing mode: the Switch must find it.
    Discoverable,
    /// The Switch found it (STATUS 2 or 3).
    Connecting,
    /// STATUS 4.
    Done,
    Failed,
}

/// A frame to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairAction {
    /// COMMAND 0x02.
    AskStatus,
    /// COMMAND 0x01: forget the stored Switch and become discoverable.
    SendPair,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    /// Waiting for the first STATUS.
    WaitStatus {
        end: f64,
        next_ask: f64,
    },
    /// COMMAND 0x01 every 500 ms until STATUS (newer than `seen`) says pairing.
    Sending {
        seen: u16,
        end: f64,
        next_send: f64,
    },
    /// Confirmed: following the board's states.
    Following,
}

/// The pairing state machine.
#[derive(Debug)]
pub struct Pairing {
    phase: Phase,
    retry: bool,
    /// Python `pair_pending`: not confirmed yet, start again when the link answers.
    pending: bool,
    view: PairingView,
}

impl Default for Pairing {
    fn default() -> Self {
        Pairing::new(false)
    }
}

fn set(view: &mut PairingView, step: PairStep, message: Option<String>) {
    view.step = step;
    view.message = message;
}

impl Pairing {
    /// `retry`: start again after a failure when the next link answers (Python's behaviour).
    pub fn new(retry: bool) -> Self {
        Pairing {
            phase: Phase::Idle,
            retry,
            pending: false,
            view: PairingView::default(),
        }
    }

    /// What `BridgeState.pairing` shows.
    pub fn view(&self) -> &PairingView {
        &self.view
    }

    /// A pairing attempt is under way (it needs the link).
    pub fn active(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }

    /// Python `pair_pending`: the attempt is not confirmed and will resume with the next link.
    pub fn pending(&self) -> bool {
        self.pending
    }

    /// The user asked to pair (`Command::Pair`).
    pub fn start(&mut self, now: f64) -> Vec<String> {
        self.pending = true;
        self.begin(now)
    }

    fn begin(&mut self, now: f64) -> Vec<String> {
        self.phase = Phase::WaitStatus {
            end: now + STATUS_TIMEOUT,
            next_ask: now,
        };
        set(
            &mut self.view,
            PairStep::Asking,
            Some("waiting for the first STATUS frame from the ESP32".to_string()),
        );
        vec!["pairing: waiting for the first STATUS frame from the ESP32 ...".to_string()]
    }

    /// The page's "Cancel": forget the attempt. The firmware keeps its own pairing window.
    pub fn cancel(&mut self) {
        self.phase = Phase::Idle;
        self.pending = false;
        set(&mut self.view, PairStep::Idle, None);
    }

    /// The serial link went away. Without `retry` an attempt under way fails; with it, it resumes with
    /// the next link.
    pub fn link_lost(&mut self) -> Vec<String> {
        if self.phase == Phase::Idle && self.view.step != PairStep::Done {
            return Vec::new();
        }
        let was_active = self.active();
        self.phase = Phase::Idle;
        if self.view.step == PairStep::Done {
            set(&mut self.view, PairStep::Idle, None);
            return Vec::new();
        }
        if !was_active {
            return Vec::new();
        }
        if self.retry {
            set(
                &mut self.view,
                PairStep::Asking,
                Some("waiting for the serial link to come back".to_string()),
            );
            vec!["pairing: the serial link was lost; will retry when it is back".to_string()]
        } else {
            self.pending = false;
            let msg = "the serial link was lost before the ESP32 confirmed pairing".to_string();
            set(&mut self.view, PairStep::Failed, Some(msg.clone()));
            vec![format!("pairing: {msg}")]
        }
    }

    /// A new link answered with its first STATUS: resume a retrying attempt.
    pub fn link_ready(&mut self, now: f64) -> Vec<String> {
        if self.retry && self.pending && !self.active() {
            return self.begin(now);
        }
        Vec::new()
    }

    /// One step. `status` is the latest STATUS of the current link (`None` before the first), `out`
    /// receives the frames to write. Returns log lines.
    pub fn poll(
        &mut self,
        now: f64,
        status: Option<StatusSnapshot>,
        out: &mut Vec<PairAction>,
    ) -> Vec<String> {
        let mut log = Vec::new();
        if let Phase::WaitStatus { end, next_ask } = self.phase {
            if let Some(st) = status {
                self.phase = Phase::Sending {
                    seen: st.count,
                    end: now + PAIR_TIMEOUT,
                    next_send: now,
                };
            } else if now >= end {
                self.phase = Phase::Idle;
                let mut msg = format!(
                    "no STATUS frame from the ESP32 within {STATUS_TIMEOUT:.0} s (wrong port, \
                     board resetting, or firmware not running); pairing NOT started."
                );
                if self.retry {
                    msg.push_str(" Will retry if the serial link reconnects.");
                } else {
                    self.pending = false;
                }
                set(&mut self.view, PairStep::Failed, Some(msg.clone()));
                log.push(format!("pairing: {msg}"));
                return log;
            } else if now >= next_ask {
                out.push(PairAction::AskStatus);
                self.phase = Phase::WaitStatus {
                    end,
                    next_ask: now + PAIR_RESEND,
                };
                return log;
            } else {
                return log;
            }
        }
        if let Phase::Sending {
            seen,
            end,
            next_send,
        } = self.phase
        {
            // Only a STATUS received after the command confirms it.
            if let Some(st) = status.filter(|st| st.count != seen && st.state == STATE_PAIRING) {
                self.phase = Phase::Following;
                self.pending = false;
                let msg = "On the Switch 2 open Controllers > Change Grip/Order, then press L + R"
                    .to_string();
                set(&mut self.view, PairStep::Discoverable, Some(msg));
                log.push(
                    "pairing confirmed (ESP32 is discoverable): put the Switch on 'Change \
                     Grip/Order' (or Controllers > Pair) now"
                        .to_string(),
                );
                let _ = st;
                return log;
            }
            if now >= next_send {
                if now >= end {
                    self.phase = Phase::Idle;
                    let last =
                        status.map_or("unknown", |s| status_name(s.state).unwrap_or("unknown"));
                    let mut msg = format!(
                        "the ESP32 did not enter pairing mode within {PAIR_TIMEOUT:.0} s \
                         (last state: {last}); pairing NOT confirmed."
                    );
                    if self.retry {
                        msg.push_str(" Will retry if the serial link reconnects.");
                    } else {
                        self.pending = false;
                    }
                    set(&mut self.view, PairStep::Failed, Some(msg.clone()));
                    log.push(format!("pairing: {msg}"));
                    return log;
                }
                out.push(PairAction::SendPair);
                self.phase = Phase::Sending {
                    seen,
                    end,
                    next_send: now + PAIR_RESEND,
                };
            }
            return log;
        }
        if self.phase == Phase::Following {
            if let Some(st) = status {
                self.follow(st, &mut log);
            }
        } else if self.view.step == PairStep::Done {
            // Done stays on screen while the Switch is connected, then goes back to idle.
            if status.is_none_or(|s| s.state != STATE_STREAMING) {
                set(&mut self.view, PairStep::Idle, None);
            }
        }
        log
    }

    fn follow(&mut self, st: StatusSnapshot, log: &mut Vec<String>) {
        let before = self.view.step;
        match st.state {
            STATE_PAIRING => {
                set(
                    &mut self.view,
                    PairStep::Discoverable,
                    Some(
                        "On the Switch 2 open Controllers > Change Grip/Order, then press L + R"
                            .to_string(),
                    ),
                );
            }
            2 => set(
                &mut self.view,
                PairStep::Connecting,
                Some("Connecting to the Switch".to_string()),
            ),
            3 => set(
                &mut self.view,
                PairStep::Connecting,
                Some("Handshake with the Switch".to_string()),
            ),
            STATE_STREAMING => {
                self.phase = Phase::Idle;
                set(
                    &mut self.view,
                    PairStep::Done,
                    Some(format!("Paired: player LEDs 0x{:02X}", st.leds)),
                );
            }
            _ => {
                // 0: the pairing window closed with no Switch.
                self.phase = Phase::Idle;
                set(
                    &mut self.view,
                    PairStep::Failed,
                    Some("the ESP32 left pairing mode before a Switch connected".to_string()),
                );
            }
        }
        if self.view.step != before {
            if let Some(m) = &self.view.message {
                log.push(format!("pairing: {m}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scripted ESP32 behind the state machine: periodic STATUS, a pairing reply, like Python's
    /// `FakeEsp`. `run` drives `poll` on a 10 ms clock.
    struct Rig {
        now: f64,
        pairing: Pairing,
        count: u16,
        state: u8,
        next_status: f64,
        boot: f64,
        pairs_needed: Option<usize>,
        pair_sends: Vec<f64>,
        first_status_at: Option<f64>,
        status_asks: usize,
        log: Vec<String>,
    }

    impl Rig {
        fn new(boot: f64, pairs_needed: Option<usize>, state: u8, retry: bool) -> Rig {
            Rig {
                now: 1000.0,
                pairing: Pairing::new(retry),
                count: 0,
                state,
                next_status: 1000.0 + boot,
                boot,
                pairs_needed,
                pair_sends: Vec::new(),
                first_status_at: None,
                status_asks: 0,
                log: Vec::new(),
            }
        }

        fn deliver(&mut self) {
            self.count += 1;
            self.first_status_at.get_or_insert(self.now);
        }

        fn status(&self) -> Option<StatusSnapshot> {
            (self.count > 0).then_some(StatusSnapshot {
                state: self.state,
                leds: 0,
                count: self.count,
            })
        }

        fn step(&mut self, dt: f64) {
            self.now += dt;
            while self.now >= self.next_status {
                self.deliver();
                self.next_status += 1.0;
            }
            let mut out = Vec::new();
            let st = self.status();
            let lines = self.pairing.poll(self.now, st, &mut out);
            self.log.extend(lines);
            for a in out {
                match a {
                    PairAction::AskStatus => {
                        self.status_asks += 1;
                        if self.now >= 1000.0 + self.boot {
                            self.deliver();
                        }
                    }
                    PairAction::SendPair => {
                        self.pair_sends.push(self.now);
                        if self
                            .pairs_needed
                            .is_some_and(|n| self.pair_sends.len() >= n)
                        {
                            self.state = 1;
                            self.deliver();
                        }
                    }
                }
            }
        }

        fn run_until(&mut self, limit: f64, mut done: impl FnMut(&Rig) -> bool) {
            let end = self.now + limit;
            while self.now < end && !done(self) {
                self.step(0.01);
            }
        }
    }

    #[test]
    fn pair_waits_for_the_first_status_then_repeats_until_pairing() {
        let mut r = Rig::new(1.2, Some(3), 3, false);
        r.pairing.start(r.now);
        r.run_until(30.0, |r| r.pairing.view().step == PairStep::Discoverable);
        assert_eq!(r.pairing.view().step, PairStep::Discoverable);
        assert_eq!(r.pair_sends.len(), 3);
        assert!(
            r.pair_sends[0] >= r.first_status_at.unwrap(),
            "never before the first STATUS"
        );
        let gaps: Vec<f64> = r.pair_sends.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.iter().all(|g| (g - 0.5).abs() <= 0.02), "{gaps:?}");
        assert!(!r.pairing.pending(), "confirmed");
    }

    #[test]
    fn pair_confirms_when_already_discoverable() {
        let mut r = Rig::new(0.3, None, 1, false);
        r.pairing.start(r.now);
        r.run_until(30.0, |r| r.pairing.view().step == PairStep::Discoverable);
        assert_eq!(r.pairing.view().step, PairStep::Discoverable);
        // confirmed by the next periodic STATUS (1 s later), so the command was sent twice
        assert_eq!(r.pair_sends.len(), 2);
    }

    #[test]
    fn pair_times_out_when_the_esp32_never_enters_pairing() {
        let mut r = Rig::new(0.2, None, 3, false);
        let start = r.now;
        r.pairing.start(start);
        r.run_until(30.0, |r| r.pairing.view().step == PairStep::Failed);
        assert_eq!(r.pairing.view().step, PairStep::Failed);
        let took = r.now - start;
        assert!((10.0..=12.5).contains(&took), "{took}");
        assert!(r.pair_sends.len() >= 15, "{}", r.pair_sends.len()); // every 0.5 s for ~10 s
        let msg = r.pairing.view().message.clone().unwrap();
        assert!(
            msg.contains("NOT confirmed") && msg.contains("last state: connected (handshake)"),
            "{msg}"
        );
        assert!(r.log.iter().any(|l| l.contains("NOT confirmed")));
    }

    #[test]
    fn pair_times_out_without_any_status() {
        let mut r = Rig::new(1.0e9, None, 3, false);
        let start = r.now;
        r.pairing.start(start);
        r.run_until(30.0, |r| r.pairing.view().step == PairStep::Failed);
        let took = r.now - start;
        assert!((10.0..=10.1).contains(&took), "{took}");
        assert!(
            r.pair_sends.is_empty(),
            "no pairing command without a STATUS"
        );
        assert!(
            r.status_asks >= 15,
            "it keeps asking for STATUS: {}",
            r.status_asks
        );
        assert!(r
            .pairing
            .view()
            .message
            .clone()
            .unwrap()
            .contains("no STATUS frame"));
    }

    #[test]
    fn pair_pending_stays_set_until_confirmed_and_resumes_on_the_next_link() {
        let mut r = Rig::new(0.2, None, 3, true);
        r.pairing.start(r.now);
        assert!(r.pairing.pending());
        r.run_until(30.0, |r| r.pairing.view().step == PairStep::Failed);
        assert!(r.pairing.pending(), "not confirmed: retry on reconnect");
        assert!(r
            .pairing
            .view()
            .message
            .clone()
            .unwrap()
            .contains("Will retry"));
        // the link reconnects: a new ESP32 that does enter pairing
        r.pair_sends.clear();
        r.count = 0;
        r.pairs_needed = Some(1);
        r.next_status = r.now + 0.2;
        r.pairing.link_ready(r.now);
        r.run_until(30.0, |r| r.pairing.view().step == PairStep::Discoverable);
        assert_eq!(r.pairing.view().step, PairStep::Discoverable);
        assert!(!r.pairing.pending());
    }

    #[test]
    fn without_retry_a_failed_attempt_is_not_resumed() {
        let mut r = Rig::new(1.0e9, None, 3, false);
        r.pairing.start(r.now);
        r.run_until(30.0, |r| r.pairing.view().step == PairStep::Failed);
        assert!(!r.pairing.pending());
        assert!(r.pairing.link_ready(r.now).is_empty());
        assert!(!r.pairing.active());
    }

    #[test]
    fn a_lost_link_fails_the_attempt_or_parks_it_when_retrying() {
        let mut r = Rig::new(0.2, None, 3, false);
        r.pairing.start(r.now);
        r.run_until(1.0, |_| false);
        r.pairing.link_lost();
        assert_eq!(r.pairing.view().step, PairStep::Failed);
        assert!(!r.pairing.active());

        let mut r = Rig::new(0.2, None, 3, true);
        r.pairing.start(r.now);
        r.run_until(1.0, |_| false);
        r.pairing.link_lost();
        assert_eq!(r.pairing.view().step, PairStep::Asking);
        assert!(r.pairing.pending() && !r.pairing.active());
        assert!(
            !r.pairing.link_ready(r.now).is_empty(),
            "resumes with the new link"
        );
        assert!(r.pairing.active());
    }

    #[test]
    fn after_confirmation_it_follows_the_switch_to_done_and_back_to_idle() {
        let mut r = Rig::new(0.1, Some(1), 3, false);
        r.pairing.start(r.now);
        r.run_until(10.0, |r| r.pairing.view().step == PairStep::Discoverable);
        for (state, step) in [
            (2u8, PairStep::Connecting),
            (3, PairStep::Connecting),
            (4, PairStep::Done),
        ] {
            r.state = state;
            r.deliver();
            r.step(0.01);
            assert_eq!(r.pairing.view().step, step, "state {state}");
        }
        assert!(r
            .pairing
            .view()
            .message
            .clone()
            .unwrap()
            .contains("player LEDs"));
        // while streaming it stays; when the Switch goes away it returns to idle
        r.step(0.01);
        assert_eq!(r.pairing.view().step, PairStep::Done);
        r.state = 0;
        r.deliver();
        r.step(0.01);
        assert_eq!(r.pairing.view().step, PairStep::Idle);
    }

    #[test]
    fn leaving_pairing_mode_without_a_switch_is_a_failure_and_cancel_clears_it() {
        let mut r = Rig::new(0.1, Some(1), 3, false);
        r.pairing.start(r.now);
        r.run_until(10.0, |r| r.pairing.view().step == PairStep::Discoverable);
        r.state = 0;
        r.deliver();
        r.step(0.01);
        assert_eq!(r.pairing.view().step, PairStep::Failed);
        r.pairing.cancel();
        assert_eq!(r.pairing.view(), &PairingView::default());
    }
}
