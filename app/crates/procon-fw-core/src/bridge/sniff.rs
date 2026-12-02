//! Link policy and the repairs that run in the stack's own task (`apply_default_link_policy`,
//! `apply_peer_sniff_policy`, `policy_enforce_cb`, `watch_repair_cb`, `watch_disconnect_cb`,
//! `hid_flags_cb`): F57, F60, F61, F62, F66, F67.
//!
//! # Sniff, key 0x04
//!
//! - `0` always active: once streaming runs the link policy is cleared on the live link and a link that
//!   still enters sniff is forced active (the manager's enforcer). Firmware 0.5.0 and older.
//! - `1` allow: the sniff mode the Switch asks for is kept.
//! - `2` auto (default since 0.5.1): `0` while the Switch only has this controller, `1` when it needs the air
//!   time.
//!
//! # Auto
//!
//! The Switch asks for a sniff interval of 8 slots (5 ms) when this is its only controller, and the stream
//! holds at 125 reports a second when that is refused. With Bluetooth audio, or another controller, it asks
//! for 24 slots (15 ms) and ends the link (HCI reason 0x13, `acl disconnected, reason 0x113`) a few seconds
//! after it is refused, again and again for as long as the audio plays. So:
//!
//! 1. A sniff of at least `sniff_auto_min_slots` slots (16, 10 ms) is accepted for the rest of the link: the
//!    policy is allowed again if it was cleared, nothing is forced active. A shorter one is refused as with
//!    key 0x04 = 0.
//! 2. Safety net: the Switch also ends links that asked for a short sniff while the audio plays. A drop with
//!    0x113 within `sniff_drop_window_ms` of a refused sniff counts; `sniff_strikes` of them within
//!    `sniff_strike_span_ms` and sniff is accepted on every following link ("learned"). Standby, a CONFIG of
//!    key 0x04 or 0xFF and a reset forget it, and so does a link the Switch holds in active mode for
//!    `sniff_active_hold_ms` while streaming (the audio stopped).
//! 3. A link that leaves sniff on its own just runs active: sniff is never forced.
//! 4. Where sniff is allowed (keys 1 and 2, not refused on the link) Bluedroid's own power manager is kept out of
//!    the link's mode changes (`StackQuirks::pm_quiet`): it asked for its own 10..18 slot sniff after every report
//!    and woke the Switch's 24 slots to get it, and the mode changes crossing on the air left the controller with all
//!    9 ACL buffers full and no packet returned (the stuck links of 2026-12-02).
//! 5. A sniffing link gets one report per sniff interval (`sniff_pace_ms`), and the pace stays a second after it left.

use crate::hal::{Platform, QuirkOp};
use crate::rtcfg::{SNIFF_ACTIVE, SNIFF_ALLOW, SNIFF_AUTO};
use crate::time::Ms32;

use super::Bridge;

/// `Flags::sniff_view` (0 = no auto decision logged on this link yet): the last one was "sniff accepted".
const VIEW_ACCEPTED: u8 = 1;
/// ... the last one was "link active again".
const VIEW_ACTIVE: u8 = 2;
/// A link ended by the Switch: `0x100 | HCI reason 0x13 (remote user terminated)`.
const ACL_REASON_SWITCH_ENDED: u32 = 0x113;

impl<P: Platform> Bridge<P> {
    /// Run an operation that was posted with [`StackQuirks::post`](crate::hal::StackQuirks::post). The
    /// platform's trampoline calls this in the stack's own task (BTC), like the C `bt_btc_run` callbacks.
    pub fn run_quirk(&self, op: QuirkOp) {
        match op {
            QuirkOp::ApplyPolicy => {
                self.apply_default_link_policy();
                self.apply_peer_sniff_policy();
            }
            QuirkOp::EnforceSniff => self.policy_enforce(),
            QuirkOp::WatchRepair => self.watch_repair(),
            QuirkOp::WatchDisconnect => self.watch_disconnect(),
            QuirkOp::ReleaseLink => self.release_link_acl(),
            QuirkOp::ResetHidFlags => {
                if self.flag_fix_on() {
                    self.platform.reset_hid_flags_if_idle();
                }
            }
            #[cfg(feature = "debug-cmds")]
            QuirkOp::SetCongested => self.platform.debug_set_congested(),
            #[cfg(feature = "debug-cmds")]
            QuirkOp::FakePmPending => {
                let peer = self.peer.with(|p| p.link_addr);
                self.platform.debug_pm_pending(peer);
            }
            #[cfg(feature = "debug-cmds")]
            QuirkOp::StressFlip => {
                let (peer, flip) = (
                    self.peer.with(|p| p.link_addr),
                    self.mgr.with(|m| m.stress_flip),
                );
                self.platform.set_peer_sniff(flip, peer);
            }
        }
    }

    /// The stale-flag fixes are on (the debug command 0x76 switches them off, to reproduce the bug they
    /// cure).
    pub(crate) fn flag_fix_on(&self) -> bool {
        #[cfg(feature = "debug-cmds")]
        {
            !self.f.debug_no_flag_fix.get()
        }
        #[cfg(not(feature = "debug-cmds"))]
        {
            true
        }
    }

    /// Link policy that every new ACL link starts with (F60). Without the sniff bit the local controller
    /// refuses sniff requests, both Bluedroid's own and the Switch's. Takes effect on the next
    /// connection; the running link is not touched (see [`apply_peer_sniff_policy`](Self::apply_peer_sniff_policy)).
    ///
    /// Always allowed at link set-up: a Switch 2 whose sniff request is refused while the link comes up
    /// terminates it (HCI reason 0x13, about 100 ms after the HID channels open, measured). With key
    /// 0x04 = 0 sniff is refused later, on the live link, once streaming runs, which the Switch
    /// tolerates. BTC task only.
    pub(crate) fn apply_default_link_policy(&self) {
        let policy = self.cfg.tunables.link_policy_default as u16;
        self.platform.set_default_policy(policy);
        log!(
            self,
            "link policy 0x{:04X}: sniff allowed while the link comes up",
            policy
        );
    }

    /// The default policy never reaches BTA: Bluedroid's HID power manager decides from BTA's own
    /// per-peer link policy. So the live link is changed through the stack's per-peer calls, which
    /// update that record, write the policy to the controller, and wake a link that is in sniff (F61).
    /// Refused only once streaming runs. BTC task only.
    pub(crate) fn apply_peer_sniff_policy(&self) {
        if !self.f.connected.get() {
            return;
        }
        let want_cleared = self.sniff_refused();
        // Sniff is allowed on this link (keys 1 and 2, not refused now): the Switch alone decides the power
        // mode, Bluedroid's own power manager is kept out of it (see `StackQuirks::pm_quiet`). Key 0 never
        // does: its link is held active anyway.
        let quiet = !want_cleared && self.settings.allow_sniff() != SNIFF_ACTIVE;
        let (changed, quiet_due, peer) = self.peer.with(|p| {
            let changed = p.sniff_cleared != want_cleared;
            p.sniff_cleared = want_cleared;
            // Every set of the policy puts sniff back into BTA's own record; a cleared link has nothing to
            // keep out.
            if changed || !quiet {
                p.pm_quiet = false;
            }
            (changed, quiet && !p.pm_quiet, p.link_addr)
        });
        if changed {
            if want_cleared {
                // The safety net of auto counts a drop that follows within a few seconds.
                self.f
                    .sniff_refused_ms
                    .set(self.platform.now_ms().get().max(1));
            }
            self.platform.set_peer_sniff(!want_cleared, peer);
            log!(
                self,
                "sniff {} on this link (key 0x04 = {})",
                if want_cleared {
                    "cleared in the link policy"
                } else {
                    "allowed again"
                },
                self.settings.allow_sniff()
            );
        }
        if quiet_due {
            // After the set above: it puts sniff back into BTA's own record. When the stack has no record of
            // the link yet, the next call of this function tries again.
            let done = self.platform.pm_quiet(peer);
            self.peer.with(|p| p.pm_quiet = done);
            if done {
                log!(
                    self,
                    "pm: sniff is left to the Switch, our power manager makes no mode change (key 0x04 = {})",
                    self.settings.allow_sniff()
                );
            }
        }
    }

    /// Sniff is refused on this link now: the policy is cleared on it, and the manager forces a link that
    /// enters sniff anyway active. Only once streaming runs (see [`apply_default_link_policy`](Self::apply_default_link_policy)).
    ///
    /// Auto: a link that is in a long sniff right now is never refused, whichever event told it (the mode
    /// change, or a CONFIG that made auto the key while the link was already sniffing at 18 or 24 slots).
    pub(crate) fn sniff_refused(&self) -> bool {
        let f = &self.f;
        match self.settings.allow_sniff() {
            SNIFF_ACTIVE => f.streaming.get(),
            SNIFF_ALLOW => false,
            _ => {
                f.streaming.get()
                    && !f.sniff_accepted.get()
                    && !f.sniff_learned.get()
                    && !self.sniff_is_long(f.sniff_interval.get())
            }
        }
    }

    /// `slots` is a sniff interval that auto accepts for the rest of the link.
    fn sniff_is_long(&self, slots: u32) -> bool {
        slots != 0 && slots >= self.cfg.tunables.sniff_auto_min_slots
    }

    /// The link changed its sniff mode (BTC task, `ModeChange`). `was_sniff`: it was in sniff before. Key
    /// 0x04 = 2 only; the other values never look at the interval.
    ///
    /// A sniff of `sniff_auto_min_slots` or more is the Switch asking for air time: it is accepted for the rest
    /// of the link (an earlier clear of the policy is undone, and the enforcer stays quiet). Each change of the
    /// decision is logged once, however often BTA repeats the mode change.
    pub(crate) fn sniff_mode_changed(&self, sniff: bool, was_sniff: bool, slots: u32) {
        if self.sniff_decide(sniff, was_sniff, slots) {
            self.apply_peer_sniff_policy();
        }
    }

    /// The flags and LOG lines of [`sniff_mode_changed`](Self::sniff_mode_changed), no stack call: a CONFIG
    /// may run it from its own task. `true` when the link is in a sniff that is accepted now, so the policy
    /// of the link has to follow (BTC task).
    fn sniff_decide(&self, sniff: bool, was_sniff: bool, slots: u32) -> bool {
        if self.settings.allow_sniff() != SNIFF_AUTO {
            return false;
        }
        let f = &self.f;
        if sniff {
            f.sniff_active_ms.set(0);
            let long = self.sniff_is_long(slots);
            let learned = f.sniff_learned.get();
            if !(long || learned) {
                // Short: refused as with key 0x04 = 0 (the manager's enforcer wakes the link). A link that
                // accepted a long sniff before keeps it: `sniff_refused` is false for the rest of the link,
                // the 8 slot sniff the Switch alternates with 24 is kept like the long one.
                return false;
            }
            if long {
                f.sniff_accepted.set(true);
                f.sniff_refused_ms.set(0); // nothing is refused on this link any more
            }
            if f.sniff_view.swap(VIEW_ACCEPTED) != VIEW_ACCEPTED {
                if long {
                    log!(
                        self,
                        "sniff {} slots: the Switch needs the air time (Bluetooth audio?), accepted (power saving auto)",
                        slots
                    );
                } else {
                    log!(
                        self,
                        "sniff {} slots accepted: the Switch ended links after a refused sniff (power saving auto)",
                        slots
                    );
                }
            }
            long
        } else {
            if was_sniff && f.sniff_view.get() == VIEW_ACCEPTED {
                f.sniff_view.set(VIEW_ACTIVE);
                log!(self, "link active again: full report rate");
            }
            false
        }
    }

    /// A CONFIG of key 0x04 or 0xFF (RX task): a link that is in a long sniff when auto becomes the key was never
    /// judged, the mode change came while another key was set. Judge it now; the policy of the link follows in the
    /// stack's task (the caller posts it).
    pub(crate) fn sniff_config_changed(&self) {
        let slots = self.f.sniff_interval.get();
        if slots != 0 {
            let _ = self.sniff_decide(true, true, slots);
        }
    }

    /// Reports of a link that sniffs go out no faster than the controller can carry them: one per sniff
    /// interval (the Switch polls this controller once per interval; at 6 ms a 15 ms sniff fills all 9 ACL
    /// buffers of the controller within 54 ms). The pace is kept `sniff_pace_hold_ms` after the link left
    /// sniff, because the Switch puts it back within a second. 0 = no pacing: key 0 (the link is held active),
    /// an active link, a sniff of 8 slots or less (below the min gap).
    pub(crate) fn sniff_pace_ms(&self) -> u32 {
        if self.settings.allow_sniff() == SNIFF_ACTIVE {
            return 0;
        }
        let f = &self.f;
        let mut slots = f.sniff_interval.get();
        if slots == 0 {
            let until = f.sniff_pace_until_ms.get();
            if until == 0 || self.platform.now_ms().since(Ms32::new(until)) >= 0 {
                return 0;
            }
            slots = f.sniff_pace_slots.get();
        }
        // 0.625 ms a slot, rounded up.
        slots.saturating_mul(5).div_ceil(8)
    }

    /// The link left sniff (`ModeChange`, `slots` = the interval it had): the pace stays for a while.
    pub(crate) fn sniff_pace_hold(&self, slots: u32) {
        let hold = self.cfg.tunables.sniff_pace_hold_ms;
        if hold == 0 || slots == 0 {
            return;
        }
        let f = &self.f;
        f.sniff_pace_slots.set(slots);
        f.sniff_pace_until_ms
            .set(self.platform.now_ms().after(hold).get().max(1));
    }

    /// The Switch ended the link (`acl disconnected`, BTC task). Auto counts it when the Switch did it
    /// (reason 0x113: not a sleep request, not our own release) within `sniff_drop_window_ms` of a refused
    /// sniff: `sniff_strikes` of them within `sniff_strike_span_ms` and sniff is accepted on every following
    /// link, long or short.
    pub(crate) fn sniff_acl_ended(&self, reason: u32) {
        let f = &self.f;
        let tun = &self.cfg.tunables;
        if self.settings.allow_sniff() != SNIFF_AUTO
            || reason != ACL_REASON_SWITCH_ENDED
            || f.sniff_learned.get()
            || !f.connected.get()
            || f.closing.get()
            || f.standby.get()
            || f.forgetting.get()
            || f.sleep_requested.get()
        {
            return;
        }
        let t = self.platform.now_ms();
        let at = f.sniff_refused_ms.get();
        if at == 0 {
            return;
        }
        let since = t.wrapping_since(Ms32::new(at));
        if since > tun.sniff_drop_window_ms {
            return;
        }
        f.sniff_refused_ms.set(0);
        let first = Ms32::new(f.sniff_strike_ms.get());
        let strikes =
            if f.sniff_strikes.get() == 0 || t.wrapping_since(first) > tun.sniff_strike_span_ms {
                f.sniff_strike_ms.set(t.get().max(1));
                f.sniff_strikes.set(1);
                1
            } else {
                u32::from(f.sniff_strikes.inc())
            };
        log!(
            self,
            "the Switch ended the link {} ms after sniff was refused ({} of {})",
            since,
            strikes,
            tun.sniff_strikes
        );
        if strikes >= tun.sniff_strikes {
            f.sniff_learned.set(true);
            f.sniff_active_ms.set(0);
            log!(
                self,
                "sniff accepted on the next links: the Switch ended {} links within {} s after sniff was refused (power saving auto)",
                strikes,
                tun.sniff_strike_span_ms / 1000
            );
        }
    }

    /// Forget what auto learned: sniff is refused again from the next streaming start on (standby, a CONFIG
    /// of key 0x04 or 0xFF). `why` is the plain text of the LOG line, which says it only when something was
    /// learned.
    pub(crate) fn sniff_forget(&self, why: &str) {
        let f = &self.f;
        let was = f.sniff_learned.swap(false);
        f.sniff_strikes.set(0);
        f.sniff_strike_ms.set(0);
        f.sniff_active_ms.set(0);
        if was {
            log!(self, "power saving auto: sniff refused again ({})", why);
        }
    }

    /// Manager context. A learned link that has been active while streaming for `sniff_active_hold_ms` means
    /// the Switch no longer needs the air time (the audio stopped): enforce active mode again, on the live
    /// link as well.
    pub(crate) fn sniff_auto_poll(&self, t: Ms32) {
        let f = &self.f;
        if !f.sniff_learned.get() {
            return;
        }
        if !(f.connected.get() && f.streaming.get() && f.sniff_interval.get() == 0) {
            f.sniff_active_ms.set(0);
            return;
        }
        let since = f.sniff_active_ms.get();
        if since == 0 {
            f.sniff_active_ms.set(t.get().max(1));
            return;
        }
        let hold = self.cfg.tunables.sniff_active_hold_ms;
        if t.wrapping_since(Ms32::new(since)) < hold {
            return;
        }
        self.sniff_forget("the Switch kept the link active");
        if !self.post_quirk(QuirkOp::ApplyPolicy) {
            log!(self, "sniff policy change not queued");
        }
    }

    /// The clear above sometimes does not wake the link (measured: BTA decides from its own power
    /// state): the manager posts this while the link is in sniff although sniff is refused (F62). Log
    /// what the power manager believes, clear again, then force the link active.
    fn policy_enforce(&self) {
        // Auto accepted a long sniff (or learned to) after this was posted, or the key changed: nothing to
        // enforce, and above all no Exit_Sniff.
        if self.settings.allow_sniff() != SNIFF_ACTIVE && !self.sniff_refused() {
            return;
        }
        let peer = self.peer.with(|p| p.link_addr);
        let pm = self.platform.pm_state(peer);
        if pm.known {
            log!(
                self,
                "pm: acl 0x{:X} state 0x{:02X} interval {}, power command pending on 0x{:X}",
                pm.acl_handle,
                pm.state,
                pm.interval,
                pm.pend_handle
            );
        } else {
            log!(self, "pm: no ACL record, pending on 0x{:X}", pm.pend_handle);
        }
        self.peer.with(|p| p.sniff_cleared = false);
        self.apply_peer_sniff_policy();
        if !self.platform.force_active(peer) {
            log!(self, "exit sniff command not sent");
        }
    }

    /// The watchdog's repair (F66): the HID congested flag, a stale power manager, and three lines of
    /// diagnostics for the PC.
    fn watch_repair(&self) {
        let peer = self.peer.with(|p| p.link_addr);
        let pm = self.platform.pm_state(peer);
        let hid = self.platform.hid_state();
        let stale = self.platform.pm_repair(peer);
        let congested = self.platform.clear_congested();
        let r = self.f.last_refusal.get();
        log!(
            self,
            "watchdog: link stuck, repair: HID congested flag {}, power manager {} (state 0x{:02X}, interval {}, command pending on 0x{:X}); last refusal status {} reason {} type {}",
            if congested { "was set, cleared" } else { "clear" },
            if stale {
                "was stale"
            } else if pm.known {
                "looked fine"
            } else {
                "has no record"
            },
            pm.state,
            pm.interval,
            pm.pend_handle,
            r >> 16,
            (r >> 8) & 0xFF,
            r & 0xFF
        );
        log!(
            self,
            "watchdog: hid layer: flags 0x{:02X} conn state {} device state {}, ctrl cid 0x{:04X} intr cid 0x{:04X}",
            hid.conn_flags,
            hid.conn_state,
            hid.dev_state,
            hid.ctrl_cid,
            hid.intr_cid
        );
        let l2c = self.platform.l2c_state(peer);
        log!(
            self,
            "watchdog: l2cap: controller window {} of {} buffers, link {}: {} in flight of quota {}, partial {}, state {}",
            l2c.window,
            l2c.buffers,
            if l2c.known { "known" } else { "unknown" },
            l2c.sent_not_acked,
            l2c.quota,
            l2c.partial,
            l2c.link_state
        );
    }

    /// HCI Disconnect of the ACL link, for when the link is too stuck for L2CAP to close it (F67).
    fn watch_disconnect(&self) {
        let peer = self.peer.with(|p| p.link_addr);
        if !self.platform.acl_disconnect(peer) {
            // The debug command 0x77 runs this too, and in standby no watchdog is involved.
            if self.f.standby.get() {
                log!(self, "standby: ACL disconnect not sent");
            } else {
                log!(self, "watchdog: ACL disconnect not sent");
            }
        }
    }
}
