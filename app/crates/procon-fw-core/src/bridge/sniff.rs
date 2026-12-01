//! Link policy and the repairs that run in the stack's own task (`apply_default_link_policy`,
//! `apply_peer_sniff_policy`, `policy_enforce_cb`, `watch_repair_cb`, `watch_disconnect_cb`,
//! `hid_flags_cb`): F57, F60, F61, F62, F66, F67.

use crate::hal::{Platform, QuirkOp};

use super::Bridge;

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
        let want_cleared = self.settings.allow_sniff() == 0 && self.f.streaming.get();
        let peer = self.peer.with(|p| {
            if p.sniff_cleared == want_cleared {
                None
            } else {
                p.sniff_cleared = want_cleared;
                Some(p.link_addr)
            }
        });
        let Some(peer) = peer else {
            return;
        };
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

    /// The clear above sometimes does not wake the link (measured: BTA decides from its own power
    /// state): the manager posts this while the link is in sniff although sniff is refused (F62). Log
    /// what the power manager believes, clear again, then force the link active.
    fn policy_enforce(&self) {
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
