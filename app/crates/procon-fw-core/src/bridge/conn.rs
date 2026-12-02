//! Connection management: pairing, connecting, connected, dropped, forget (F53, F68..F75, F78, F57).

use crate::hal::{Platform, QuirkOp, Visibility};
use crate::identity::DEVICE_NAME;
use crate::log::write_addr;
use crate::time::Ms32;

use super::{Bridge, KEY_HOST, STATE_CONNECTING, STATE_HANDSHAKE, STATE_IDLE, STATE_PAIRING};

/// Retry delay after `fails` failed connect attempts: 1.5 s (fewer than 2), 3 s (fewer than 5), else
/// 5 s (F68).
pub const fn retry_delay_ms(fails: u32) -> u32 {
    if fails < 2 {
        1500
    } else if fails < 5 {
        3000
    } else {
        5000
    }
}

impl<P: Platform> Bridge<P> {
    /// Discoverable, waiting to be paired (STATUS 1). General discoverable, not limited: Bluedroid's
    /// limited mode writes two inquiry access codes but the ESP32 controller supports exactly one and
    /// keeps the LIAC, so a general inquiry would never get an answer. The CoD's limited-discoverable bit
    /// (0x2000, CoD 0x002508, which the Switch 2 needs) is put in by the manager's CoD enforcer.
    pub(crate) fn enter_pairing(&self) {
        self.f.connect_inflight.set(false);
        self.f.standby.set(false); // pairing ignores whether the PC is present
        self.f.standby_woken.set(false);
        self.set_state(STATE_PAIRING);
        if let Err(e) = self.platform.set_visibility(Visibility::Discoverable) {
            log!(
                self,
                "set_scan_mode(general discoverable) failed 0x{:x}",
                e.code as u32
            );
        }
        let at = self.platform.now_ms().after(500);
        self.f.log_cod_at_ms.set(at.get());
        log!(
            self,
            "pairing: discoverable as '{}' (open Change Grip/Order on the Switch)",
            DEVICE_NAME
        );
    }

    /// Wait `delay_ms`, then the manager pages the stored host (STATUS 2). Connectable so the console
    /// can also page us; not discoverable.
    pub(crate) fn enter_connecting(&self, delay_ms: u32) {
        self.f.connect_inflight.set(false);
        self.f.standby.set(false);
        self.f.standby_woken.set(false);
        let at = self.platform.now_ms().after(delay_ms);
        self.f.next_connect_ms.set(at.get());
        self.set_state(STATE_CONNECTING);
        let _ = self.platform.set_visibility(Visibility::Connectable);
        self.platform.wake_mgr();
    }

    /// The HID link opened (F78): a new session, everything per-connection reset.
    pub(crate) fn on_connected(&self, addr: [u8; 6]) {
        // Standby: nobody asked for this link (a page answered after the PC left, or the Switch paged us
        // first). It is released below, before the handshake is announced.
        let unwanted = self.f.standby.get();
        // A link that opens while pairing mode is on is the pairing link: the PC rule waits for its stream.
        self.f.pair_link.set(self.f.state.get() == STATE_PAIRING);
        self.pro.with(|p| {
            if let Some(pro) = p {
                pro.session_reset();
            }
        });
        self.f.lights.set(0);

        let f = &self.f;
        f.connect_inflight.set(false);
        f.connect_fails.set(0);
        f.busy_fails.set(0);
        f.auth_fails.set(0);
        f.sleep_requested.set(false);
        f.asleep.set(false);
        f.wake_req.set(false);
        f.sub_logged.set(0);
        f.streaming.set(false);
        f.closing.set(false);
        let floor = self.settings.min_gap_ms();
        self.pace.with(|p| {
            p.backoff.reset(floor);
            p.last_sent = crate::time::Us32::ZERO;
            p.prev_sent = crate::time::Us32::ZERO;
        });
        f.gap_ms.set(floor);
        self.input.with(|s| s.period_us = 0); // learned again from this session's INPUT frames
        f.sniff_interval.set(0);
        f.sniff_entries.set(0);
        f.sniff_entries_logged.set(0);
        f.sniff_forced.set(false);
        f.sniff_accepted.set(false); // auto decides again on every link; what it learned stays
        f.sniff_view.set(0);
        f.sniff_refused_ms.set(0);
        f.sniff_active_ms.set(0);
        f.sniff_pace_slots.set(0);
        f.sniff_pace_until_ms.set(0);
        f.pause_done.set(false);
        f.pause_active.set(false);
        self.peer.with(|p| {
            p.link_addr = addr;
            p.sniff_cleared = false; // a new ACL link starts with BTA's full default policy
            p.pm_quiet = false;
        });
        self.counters.with(|c| {
            c.txq.reset();
            c.stats.reset();
        });
        f.wake_giveup_active.set(false);
        let hold = self
            .platform
            .now_ms()
            .after(self.cfg.tunables.first_report_delay_ms);
        f.hold_until_ms.set(hold.get());
        f.conn_epoch.inc();

        // Not in standby: a stranger's link in a race must not replace the stored Switch.
        let new_host = !unwanted
            && self.peer.with(|p| {
                if !f.have_host.get() || p.host != addr {
                    p.host = addr;
                    true
                } else {
                    false
                }
            });
        if new_host {
            f.have_host.set(true);
            f.save_host_req.set(true);
            self.platform.wake_mgr();
        }
        if unwanted {
            // Before `connected`: the manager must not start a release of its own at the same time.
            self.release_unwanted_link();
        }
        f.connected.set(true);
        self.platform.wake_send();

        // Stay out of the radio's way while streaming: no page/inquiry scan.
        let _ = self.platform.set_visibility(Visibility::Hidden);
        if !unwanted {
            self.set_state(STATE_HANDSHAKE); // standby stays STATUS 0: no STATUS 3, the app sees nothing
        }
        let mut line = crate::log::LogLine::new();
        {
            use core::fmt::Write as _;
            let _ = line.write_str("connected to ");
            let _ = write_addr(&mut line, &addr);
        }
        self.send_log_line(&line);
    }

    /// The link is gone, or a connect attempt failed. Bluedroid reports a failed attempt as an OPEN
    /// and/or a CLOSE event, so the same failure can arrive twice: only the first one counts (F71).
    pub(crate) fn on_disconnected(&self) {
        let f = &self.f;
        let was_connected = f.connected.get();
        let was_inflight = f.connect_inflight.get();
        self.platform.trace(true);
        f.connected.set(false);
        f.streaming.set(false);
        f.connect_inflight.set(false);
        f.sniff_interval.set(0);
        f.release_tries.set(0);
        f.release_no_acl.set(false);
        if was_connected {
            self.send_neutral_rumble();
        }
        if f.forgetting.get() {
            return; // the forget flow decides what happens next
        }
        if !was_connected && !was_inflight {
            return; // duplicate event, or a failed incoming attempt: nothing to change
        }
        if !was_connected && f.asleep.get() {
            return; // a wake-up attempt that failed after we gave up and went idle again
        }
        if !was_connected {
            f.connect_fails.inc();
        }
        if was_connected && f.sleep_requested.get() && f.have_host.get() {
            // The Switch asked us to disconnect (it sleeps): stay idle, as a real Pro Controller.
            // Connectable but neither discoverable nor paging; a button press resumes reconnecting.
            f.sleep_requested.set(false);
            f.asleep.set(true);
            f.wake_req.set(false);
            f.connect_fails.set(0);
            // In standby (the PC is gone too) the console cannot page us either: the manager hid the
            // scan mode already and keeps it so. Before the state: the manager enters standby from
            // "idle and asleep", so it must find the scan mode set by then.
            if !f.standby.get() {
                let _ = self.platform.set_visibility(Visibility::Connectable);
            }
            self.set_state(STATE_IDLE);
            log!(
                self,
                "disconnected, Switch asleep: idle until a button is pressed"
            );
            return;
        }
        if f.standby.get() {
            // Standby: the link went because the PC is gone, or a page failed. Neither is retried. The
            // manager decides the state and the scan mode of a standby (this task is on another core, a
            // write here could land after the manager's own): nothing else to do.
            f.connect_fails.set(0);
            return;
        }
        if f.have_host.get() {
            let delay = if was_connected {
                1000
            } else {
                retry_delay_ms(f.connect_fails.get())
            };
            self.enter_connecting(delay);
        } else {
            self.enter_pairing();
        }
        if was_connected {
            log!(self, "disconnected");
        }
    }

    /// Start forgetting the host (manager context, F74): clear it and its NVS key, silence the PC's
    /// motors, stop the stream and ask the Switch to unplug the virtual cable.
    pub(crate) fn start_forget(&self, t: Ms32) {
        let f = &self.f;
        f.forget_req.set(false);
        f.forgetting.set(true);
        f.vc_unplug_done.set(false);
        f.vc_unplug_failed.set(false);
        self.mgr
            .with(|m| m.forget_deadline = t.after(self.cfg.tunables.mgr_forget_timeout_ms).get());
        f.closing.set(true); // no 0x30 while the virtual-cable unplug goes out
        f.have_host.set(false);
        self.platform.erase(KEY_HOST);
        self.platform.commit();
        log!(self, "forget: host cleared");
        self.send_neutral_rumble();
        if self.platform.virtual_cable_unplug().is_err() {
            self.finish_forget(false);
        }
    }

    /// The unplug is done (`clean`), or failed or timed out (F74). A failure restarts the firmware: the
    /// stack may still hold the old host as its virtual cable, a reboot clears that state.
    pub(crate) fn finish_forget(&self, clean: bool) {
        let f = &self.f;
        self.send_neutral_rumble(); // also before a restart: the PC must not keep rumbling
        self.platform.remove_all_bonds();
        f.forget_req.set(false); // resends of the command that arrived during the forget must not start another
        if !clean {
            log!(self, "forget: unplug failed, restarting");
            self.restart_after_delay();
            return;
        }
        f.forgetting.set(false);
        f.vc_unplug_done.set(false);
        f.vc_unplug_failed.set(false);
        f.connected.set(false);
        f.streaming.set(false);
        f.auth_fails.set(0);
        f.connect_fails.set(0);
        f.sleep_requested.set(false);
        f.asleep.set(false); // forget always ends in pairing mode, whatever the idle state was
        f.wake_req.set(false);
        f.wake_giveup_active.set(false);
        self.enter_pairing();
    }

    /// Page the stored host (manager context, F68): the HID flags are reset in the stack's task ahead of
    /// the connect request, so the connection starts clean (F57).
    pub(crate) fn do_connect(&self, t: Ms32) {
        let f = &self.f;
        f.connect_inflight.set(true);
        f.connect_start_ms.set(t.get());
        let host = self.peer.with(|p| p.host);
        // Queued ahead of the connect request in the BTC task.
        self.post_quirk(QuirkOp::ResetHidFlags);
        if self.platform.connect(host).is_err() {
            f.connect_inflight.set(false);
            let fails = f.connect_fails.inc();
            f.next_connect_ms.set(t.after(retry_delay_ms(fails)).get());
        }
    }
}
