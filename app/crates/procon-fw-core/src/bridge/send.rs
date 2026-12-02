//! The send task's decisions (`send_task`, `send_input_report`, `on_send_complete`,
//! `note_send_result`, the back-off helpers): F22, F33, F34, F37..F40, F44.

use crate::hal::Platform;
use crate::pace::{
    arrival_wait_us, hold_wait_us, max_wait_us, tick_advance, tick_due, tick_wait_us,
};
use crate::stats::BridgeStats;
use crate::time::{Ms32, Us32};

use super::state::Phase;
use super::{Bridge, SendLocal, STATE_STREAMING};

use procon_protocol::T_STATS;

/// What the send task does next, as returned by [`Bridge::send_step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendStep {
    /// Not connected, or closing: block until woken ([`System::wake_send`](crate::hal::System::wake_send)),
    /// with no timeout (`portMAX_DELAY`). The connection and every config change wake it.
    Idle,
    /// Nothing may go out yet. Arm the one-shot microsecond timer for `timer_us` (stopping a running
    /// one first), then block until the timer fires, [`System::wake_send`](crate::hal::System::wake_send)
    /// is called, or `bound_ms` milliseconds pass (`max(gap, wait) + 20 ms`, so a lost wake-up costs one
    /// pass, not the stream). Then call [`Bridge::send_step`] again.
    Wait { timer_us: u32, bound_ms: u32 },
    /// A pass ran: a report went to the stack, or the call failed and the pass is held. Stop the timer
    /// (optional: a timer that fires late only makes the loop look again) and call
    /// [`Bridge::send_step`] again at once.
    Sent,
}

/// What [`Bridge::on_send_complete`] learned about a send-complete event.
pub(crate) struct SendDone {
    /// A 0x30 report: from the event's report id.
    pub is_stream: bool,
    /// `call_us` is the time of the call this event answers (approximate pairing).
    pub call_known: bool,
    pub call_us: Us32,
}

/// The stamp `last_sent` / `prev_sent` hold for a call at `t` (0 means "none", so never 0).
const fn sent_stamp(t: Us32) -> Us32 {
    if t.get() == 0 {
        Us32::new(1)
    } else {
        t
    }
}

impl<P: Platform> Bridge<P> {
    /// One pass of the send task. Call it in a loop and act on the [`SendStep`] it returns. Decides
    /// whether a 0x30 report may go out now (the handshake tick, send mode 0 tick, send mode 1 arrival
    /// rule, the min gap, a hold, arrival alignment), and if so builds it and hands it to the stack.
    pub fn send_step(&self) -> SendStep {
        let mut loc = self.send.with(|l| *l);
        let step = self.send_pass(&mut loc);
        self.send.with(|l| *l = loc);
        step
    }

    fn send_pass(&self, loc: &mut SendLocal) -> SendStep {
        let t = &self.cfg.tunables;
        if !self.f.connected.get() || self.f.closing.get() {
            loc.phase = Phase::None;
            loc.align.disarm();
            return SendStep::Idle; // on_connected wakes us
        }

        let now64 = self.platform.micros();
        let now_us = Us32::from_micros(now64);
        self.backoff_recover(now_us);
        let streaming = self.f.streaming.get();
        let gap_ms = if streaming {
            // A sniffing link carries one report per sniff interval at most (see `sniff_pace_ms`).
            self.f.gap_ms.get().max(self.sniff_pace_ms())
        } else {
            t.handshake_interval_ms
        };
        let want = if !streaming {
            Phase::Handshake
        } else if self.settings.send_mode() == 1 {
            Phase::OnArrival
        } else {
            Phase::Fixed
        };
        if want != loc.phase {
            loc.phase = want;
            loc.tick = now_us;
        }

        // How long until a report may go out: the min gap since the last accepted send, or the
        // keep-alive deadline when no new frame is waiting (mode 1); the next fixed tick (mode 0,
        // handshake); and never during a hold (back-off, sniff pause).
        let hold = Ms32::new(self.f.hold_until_ms.get());
        let last_sent = self.pace.with(|p| p.last_sent);
        let mut due = Us32::ZERO;
        let mut wait_us;
        if loc.phase == Phase::OnArrival {
            let (pending, arrival, period) = self.input_pending_info();
            wait_us = arrival_wait_us(now_us, last_sent, gap_ms, t.keepalive_ms, pending);
            wait_us = max_wait_us(wait_us, hold_wait_us(now64, hold));
            if wait_us == 0 && pending && t.align_to_arrival() {
                // The gap is over and a frame waits: if it is already old (the report's phase has
                // crept away from the INPUT grid), the next INPUT is due soon; send that one instead
                // (deadline: max defer, then the old frame goes).
                wait_us = loc.align.wait_us(
                    now_us,
                    arrival,
                    period,
                    t.align_min_age_us,
                    t.align_max_defer_us,
                    t.align_settle_us,
                );
            }
        } else {
            due = tick_due(loc.tick, gap_ms);
            wait_us = tick_wait_us(due, now_us);
            wait_us = max_wait_us(wait_us, hold_wait_us(now64, hold));
        }
        if wait_us > 0 {
            let bound_ms = (wait_us / 1000).max(gap_ms).wrapping_add(20);
            return SendStep::Wait {
                timer_us: wait_us,
                bound_ms,
            };
        }
        loc.align.disarm();

        // Time to send: the newest INPUT, or a keep-alive from the last state when none is new.
        if loc.phase != Phase::OnArrival {
            loc.tick = tick_advance(due, now_us);
        }
        if self.f.pause_active.get() {
            self.f.pause_active.set(false);
            let held = self
                .platform
                .now_ms()
                .wrapping_since(Ms32::new(self.f.pause_start_ms.get()));
            log!(
                self,
                "sniff pause over: reports held {} ms (configured {} ms)",
                held,
                t.sniff_pause_ms
            );
        }

        let (input, fresh, claimed) = self.input_snapshot(true);
        if fresh != loc.was_fresh {
            loc.was_fresh = fresh;
            if fresh {
                log!(self, "input: active");
            } else {
                log!(
                    self,
                    "input: none for {} ms, neutral",
                    super::INPUT_TIMEOUT_MS
                );
            }
        }

        // The Switch integrates 15 ms per report: the gyro covers the real time since the last report
        // that went out (the gyro scaling mode).
        let last_sent = self.pace.with(|p| p.last_sent);
        let timer = self.timer_byte();
        let now_ms = self.platform.now_ms();
        let gyro_mode = self.settings.gyro_mode() as u8;
        let built = self.pro.with(|p| {
            let pro = p.as_mut()?;
            let elapsed = pro.elapsed_us(now_us, last_sent, gap_ms.wrapping_mul(1000));
            let mut body = [0u8; 48];
            pro.build_full(&input, timer, elapsed, gyro_mode, &mut body);
            Some((body, pro.streaming_ready(now_ms)))
        });
        let Some((body, ready)) = built else {
            self.input_unsent_restore(&claimed);
            return SendStep::Idle; // no controller yet: cannot be connected
        };

        // Not under a lock: the send can block on a full stack queue whose consumer (the BTC task,
        // in the HID callback) may be waiting for one.
        if self.f.connected.get() && !self.f.closing.get() {
            let t_call = self.platform.micros();
            let stamp = sent_stamp(Us32::from_micros(t_call));
            // Stamp first, undo on failure: a refusal event from the stack's core may arrive before
            // the call returns, and it rolls the stamp back only if it still equals its own call time.
            self.pace.with(|p| {
                p.prev_sent = p.last_sent;
                p.last_sent = stamp;
            });
            if self.send_input_report(0x30, &body, t_call).is_ok() {
                if claimed.unsent {
                    let wait = t_call.wrapping_sub(claimed.arrival_us) as u32;
                    self.counters.with(|c| c.stats.on_wait(wait));
                }
            } else {
                // The call failed (the stack is not ready, busy, no memory): nothing was sent. Hold
                // off like after a refusal, or the loop would retry at once, for ever.
                self.pace.with(|p| {
                    if p.last_sent == stamp {
                        p.last_sent = p.prev_sent;
                    }
                });
                self.f
                    .hold_until_ms
                    .set(self.platform.now_ms().after(t.send_backoff_ms).get());
                self.input_unsent_restore(&claimed);
            }
        } else {
            self.input_unsent_restore(&claimed); // closing: nothing is sent
        }

        if ready && !self.f.streaming.get() && self.f.connected.get() && !self.f.closing.get() {
            self.f.streaming.set(true);
            self.f.watch_strikes.set(0);
            let enforce = self.platform.now_ms().after(t.mgr_sniff_enforce_ms);
            self.f.sniff_enforce_ms.set(enforce.get());
            self.f.sniff_enforce_tries.set(0);
            self.set_state(STATE_STREAMING);
            if self.settings.allow_sniff() != crate::rtcfg::SNIFF_ALLOW
                && !self.post_quirk(crate::hal::QuirkOp::ApplyPolicy)
            {
                log!(self, "sniff policy change not queued");
            }
            log!(
                self,
                "handshake done, streaming 0x30: min gap {} ms, mode {}",
                self.f.gap_ms.get(),
                self.settings.send_mode()
            );
        }
        SendStep::Sent
    }

    /// Send an input report. Every call is queued with its time (and whether it is a 0x30 report) so
    /// the send-complete event, which comes back in the same order, can be timed. `t_call` is the
    /// time of the call, taken by the caller.
    pub(crate) fn send_input_report(
        &self,
        id: u8,
        body: &[u8; 48],
        t_call: i64,
    ) -> Result<(), crate::hal::StackError> {
        let is_stream = id == 0x30;
        self.counters
            .with(|c| c.txq.push(Us32::from_micros(t_call), is_stream));
        let r = self.platform.send_report(id, body);
        if r.is_err() {
            // Refused at the call: no event will follow.
            self.counters.with(|c| {
                c.txq.unpush();
                if is_stream {
                    c.stats.on_refused();
                }
            });
        }
        r
    }

    /// The outcome of a send call (`ESP_HIDD_SEND_REPORT_EVT`). Whether it is a 0x30 report comes from
    /// the event itself (its report id), never from the queue: a refused 0x21 reply must not look like
    /// a refused stream report. The call it answers is the oldest one still queued (events keep call
    /// order); that pairing is approximate, so a queued entry of the other kind is discarded without a
    /// timing sample.
    pub(crate) fn on_send_complete(&self, report_id: u8, ok: bool) -> SendDone {
        let is_stream = report_id == 0x30;
        let now = self.platform.now_us();
        self.counters.with(|c| {
            let popped = c.txq.pop();
            let (t0, q_stream) = popped.unwrap_or((Us32::ZERO, false));
            let call_known = popped.is_some() && q_stream == is_stream;
            if is_stream {
                if ok {
                    c.stats.on_accepted();
                    self.f.accepted_total.inc();
                } else {
                    c.stats.on_refused();
                }
                if call_known {
                    c.stats.on_done(now.wrapping_since(t0));
                }
            }
            SendDone {
                is_stream,
                call_known,
                call_us: t0,
            }
        })
    }

    /// Result of a send call (send-complete event, BTC task). Recovery of a backed-off gap is by time
    /// and runs in the send task ([`backoff_recover`](Self::backoff_recover)), so a good send needs no
    /// bookkeeping.
    pub(crate) fn note_send_result(&self, ok: bool, d: &SendDone) {
        let t = &self.cfg.tunables;
        let hold = |s: &Self| {
            s.f.hold_until_ms
                .set(s.platform.now_ms().after(t.send_backoff_ms).get());
        };
        if !d.is_stream {
            if !ok {
                hold(self); // a refused reply backs off too
            }
            return; // the gap bookkeeping follows the 0x30 stream only
        }
        if ok {
            return;
        }
        // The stack refused the report (congestion): hold, and slow down if the congestion goes on
        // (at most one doubling per window).
        hold(self);
        let now = self.platform.now_us();
        let call = if d.call_known { d.call_us } else { now }; // unknown call: count it as recent
        let (doubled, gap) = self.pace.with(|p| {
            // The refused one carried nothing: its motion goes into the next report. Roll the "last
            // sent" time back only if it is still this call's (a newer send may have replaced it).
            if d.call_known {
                let stamp = sent_stamp(d.call_us);
                if p.last_sent == stamp {
                    p.last_sent = p.prev_sent;
                } else if p.prev_sent == stamp {
                    p.prev_sent = Us32::ZERO; // its predecessor is unknown
                }
            }
            let doubled = p
                .backoff
                .on_refusal(call, now, t.gap_max_ms, t.gap_backoff_window_ms);
            (doubled, p.backoff.gap_ms)
        });
        self.f.gap_ms.set(gap);
        if doubled {
            let r = self.f.last_refusal.get();
            log!(
                self,
                "send refused (status {} reason {}), gap now {} ms",
                r >> 16,
                (r >> 8) & 0xFF,
                gap
            );
        }
    }

    /// Quiet time since the last refusal halves a backed-off gap; every send-task pass checks.
    fn backoff_recover(&self, now_us: Us32) {
        let t = &self.cfg.tunables;
        let floor = self.settings.min_gap_ms();
        let (halved, gap) = self.pace.with(|p| {
            let halved = p.backoff.recover(now_us, floor, t.gap_recover_ms);
            (halved, p.backoff.gap_ms)
        });
        self.f.gap_ms.set(gap);
        if halved {
            log!(
                self,
                "no refusal for {} ms, gap back to {} ms",
                t.gap_recover_ms,
                gap
            );
        }
    }

    /// No back-off: the effective gap is the configured one (a connection, or a CONFIG of the gap).
    pub(crate) fn backoff_reset(&self) {
        let floor = self.settings.min_gap_ms();
        self.pace.with(|p| p.backoff.reset(floor));
        self.f.gap_ms.set(floor);
    }

    /// STATS frame (PROTOCOL.md 0x23): the last second, then the counters start over.
    pub(crate) fn push_stats(&self) {
        let snap = self.counters.with(|c| {
            let snap = c.stats;
            c.stats = BridgeStats::new();
            snap
        });
        let ctx = crate::stats::StatsContext {
            sniff_interval: self.f.sniff_interval.get() as u16,
            min_gap_ms: self.settings.min_gap_ms() as u16,
            send_mode: self.settings.send_mode() as u16,
            gyro_mode: self.settings.gyro_mode() as u16,
            allow_sniff: self.settings.allow_sniff() as u16,
            effective_gap_ms: self.f.gap_ms.get() as u16,
        };
        self.platform.send(T_STATS, &snap.pack(&ctx));
    }
}
