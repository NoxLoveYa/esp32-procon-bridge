//! The manager task (`mgr_task`): everything slow or blocking. NVS, connect attempts, forgetting the
//! host, the wake and give-up of an idle firmware, the CoD enforcer, the sniff enforcer and the
//! stuck-link watchdog (F50, F51, F52, F62, F65, F67..F69, F72, F73, F74).

use crate::hal::{Platform, QuirkOp, Visibility};
use crate::identity::COD_VALUE;
use crate::settings::PersistOp;
use crate::time::Ms32;
use crate::watch::WatchAction;

use super::{Bridge, KEY_HOST, STATE_CONNECTING, STATE_IDLE, WATCH_STRIKES_BEFORE_RESTART};

/// `time_reached(t, deadline)`: `t` is at or after `deadline`, wrap-safe.
pub(super) fn reached(t: Ms32, deadline: Ms32) -> bool {
    t.since(deadline) >= 0
}

/// HCI Write Scan Enable (the relatch of the scan after a CoD rewrite).
pub(super) const SCAN_ENABLE: u16 = 0x0C1A;
/// Raw HCI reads that tell what the controller itself is doing (F52).
const PROBES: [u16; 4] = [0x0C19, 0x0C38, 0x0C39, 0x0C23];

impl<P: Platform> Bridge<P> {
    /// One pass of the manager task. Call it every 200 ms, and at once when
    /// [`System::wake_mgr`](crate::hal::System::wake_mgr) was called. The only context that writes NVS
    /// and blocks ([`System::delay_ms`](crate::hal::System::delay_ms)).
    pub fn mgr_poll(&self) {
        let f = &self.f;
        let tun = &self.cfg.tunables;
        let t = self.platform.now_ms();

        // Flash write: only here, never on the UART or the send task.
        if self.settings.take_dirty() {
            self.settings.persist_ops(|op| match op {
                PersistOp::Set { key, value } => {
                    self.platform.set_u16(key, value);
                }
                PersistOp::Erase { key } => {
                    self.platform.erase(key);
                }
            });
            self.platform.commit();
        }

        // The controller's answers to the probes: queued by the stack's task, printed here (its stack is small).
        self.drain_hci_results();

        self.enforce_cod();
        let rescan = self.mgr.with(|m| m.cod_rescan_at);
        if rescan != 0 && reached(t, Ms32::new(rescan)) {
            self.mgr.with(|m| m.cod_rescan_at = 0);
            self.relatch_scan_enable();
        }

        let log_at = f.log_cod_at_ms.get();
        if log_at != 0 && reached(t, Ms32::new(log_at)) {
            f.log_cod_at_ms.set(0);
            if let Some(cod) = self.platform.cod() {
                log!(self, "class of device 0x{:06X} (want 0x002508)", cod);
            }
            self.log_visibility();
            self.probe_controller();
        }

        if f.save_host_req.get() {
            f.save_host_req.set(false);
            let host = self.peer.with(|p| p.host);
            self.platform.set_addr(KEY_HOST, host);
            self.platform.commit();
        }

        if f.host_gone_req.get() {
            f.host_gone_req.set(false);
            f.have_host.set(false);
            self.platform.erase(KEY_HOST);
            self.platform.commit();
            f.connected.set(false);
            f.streaming.set(false);
            f.sleep_requested.set(false);
            f.asleep.set(false);
            f.wake_req.set(false);
            f.wake_giveup_active.set(false);
            self.send_neutral_rumble();
            log!(self, "Switch unplugged us; waiting for pairing");
            self.enter_pairing();
            return;
        }

        // The PC is back: leave standby before a button press wakes the firmware.
        self.standby_leave_poll();
        // The boot request of the stack's task, and an idle firmware that no task owns.
        self.standby_repair_poll();

        if f.wake_req.get() {
            f.wake_req.set(false);
            if f.asleep.get() && f.have_host.get() && !f.connected.get() && !f.forgetting.get() {
                f.asleep.set(false);
                f.connect_fails.set(0);
                log!(self, "button pressed while idle: reconnecting");
                f.wake_giveup_active.set(true);
                self.mgr
                    .with(|m| m.wake_giveup = t.after(tun.mgr_wake_giveup_ms).get());
                self.enter_connecting(0);
            }
        }
        if f.wake_giveup_active.get() {
            let giveup = Ms32::new(self.mgr.with(|m| m.wake_giveup));
            if f.connected.get() || f.state.get() != STATE_CONNECTING || !f.have_host.get() {
                f.wake_giveup_active.set(false); // connected, or something else took over
            } else if reached(t, giveup) && !f.forgetting.get() {
                // The Switch is not answering the wake-up: idle again until the next button press.
                f.wake_giveup_active.set(false);
                f.asleep.set(true);
                f.wake_req.set(false);
                f.connect_inflight.set(false);
                f.connect_fails.set(0);
                self.set_state(STATE_IDLE);
                let _ = self.platform.set_visibility(Visibility::Connectable);
                log!(
                    self,
                    "no reconnect after {} s: idle until a button is pressed",
                    tun.mgr_wake_giveup_ms / 1000
                );
            }
        }

        if f.forget_req.get() && !f.forgetting.get() {
            self.start_forget(t);
        }
        if f.forgetting.get() {
            let deadline = Ms32::new(self.mgr.with(|m| m.forget_deadline));
            if f.vc_unplug_done.get() {
                self.finish_forget(true);
            } else if f.vc_unplug_failed.get() || reached(t, deadline) {
                self.finish_forget(false);
            }
            return;
        }

        if f.disconnect_req.get() {
            f.disconnect_req.set(false);
            if f.connected.get() {
                log!(self, "Switch asked to disconnect");
                f.closing.set(true); // stop every 0x30 before the stack is asked to disconnect
                if self.platform.disconnect().is_err() {
                    f.sleep_requested.set(false); // no drop will follow: a later one is not a sleep
                    f.closing.set(false); // still connected: resume the stream
                    self.platform.wake_send();
                }
            }
        }

        // The PC is gone: stop paging, release the link, wait in standby.
        if self.standby_enter_poll(t) {
            return; // restarting
        }

        let enforce_at = Ms32::new(f.sniff_enforce_ms.get());
        if f.streaming.get() && f.connected.get() && reached(t, enforce_at.after(2000)) {
            // Debug build: the per-report trace floods the log; off 2.4 s into streaming.
            self.platform.trace(false);
        }
        self.sniff_auto_poll(t);
        if f.streaming.get()
            && f.connected.get()
            && self.sniff_refused()
            && f.sniff_interval.get() != 0
            && reached(t, enforce_at)
        {
            f.sniff_enforce_ms
                .set(t.after(tun.mgr_sniff_enforce_ms).get());
            let tries = f.sniff_enforce_tries.get();
            f.sniff_enforce_tries.inc();
            if tries < 10 {
                log!(
                    self,
                    "sniff {} slots although refused: clearing the link policy again (try {})",
                    f.sniff_interval.get(),
                    tries.wrapping_add(1)
                );
            }
            self.post_quirk(QuirkOp::EnforceSniff);
        }

        if self.watchdog_poll(t) {
            return; // restarting
        }
        #[cfg(feature = "debug-cmds")]
        self.stress_poll(t);

        let start = Ms32::new(f.connect_start_ms.get());
        if f.connect_inflight.get() && t.wrapping_since(start) > tun.mgr_connect_stuck_ms {
            f.connect_inflight.set(false);
            let fails = f.connect_fails.inc();
            f.next_connect_ms
                .set(t.after(super::retry_delay_ms(fails)).get());
        }
        if f.busy_fails.get() >= tun.mgr_busy_fails_before_restart {
            // The HID layer is stuck "connecting"; only a restart clears it.
            log!(self, "hid layer stuck busy, restarting");
            self.restart_after_delay();
            return;
        }

        #[cfg(feature = "debug-cmds")]
        let no_page = {
            let until = f.nopage_until_ms.get();
            until != 0 && !reached(t, Ms32::new(until))
        };
        #[cfg(not(feature = "debug-cmds"))]
        let no_page = false;
        if f.state.get() == STATE_CONNECTING
            && f.have_host.get()
            && !f.connected.get()
            && !f.connect_inflight.get()
            && !no_page
            && reached(t, Ms32::new(f.next_connect_ms.get()))
        {
            self.do_connect(t);
        }
    }

    /// Link up and no 0x30 report accepted for a while: repair, then drop the link (the normal
    /// reconnect follows), then restart (F65, F67). Never sit for ever at "0 reports a second".
    /// Returns `true` when it restarted the firmware.
    fn watchdog_poll(&self, t: Ms32) -> bool {
        let f = &self.f;
        let accepted = f.accepted_total.get();
        let epoch = f.conn_epoch.get();
        self.mgr.with(|m| {
            if epoch != m.watch_epoch {
                m.watch_epoch = epoch;
                m.watch.reset(t, accepted);
            }
        });
        let linked =
            f.connected.get() && !f.closing.get() && !f.forgetting.get() && !f.asleep.get();
        let action = self
            .mgr
            .with(|m| m.watch.poll(t, linked, accepted, &self.limits));
        let restart = match action {
            WatchAction::Repair => {
                self.platform.trace(true);
                if !self.post_quirk(QuirkOp::WatchRepair) {
                    log!(self, "watchdog: repair not queued");
                }
                false
            }
            WatchAction::Disconnect if self.controller_wedged() => {
                // The controller holds every ACL buffer of the link and has returned none for 2.5 s (the five
                // stalls of 2026-12-02: window 0 of 9, 9 in flight): the HCI disconnect of this stage was never
                // answered either (no `acl disconnected` in the 2 s after it, five times of five), so it only
                // costs 2 s. Only a restart recovers: the controller restarts with the firmware.
                log!(
                    self,
                    "watchdog: no report accepted for {} ms, the controller returns no packet: restarting the firmware",
                    self.limits.disconnect_ms
                );
                self.send_neutral_rumble();
                self.restart_after_delay();
                return true;
            }
            WatchAction::Disconnect => {
                let strikes = f.watch_strikes.inc();
                if strikes < WATCH_STRIKES_BEFORE_RESTART {
                    log!(
                        self,
                        "watchdog: no report accepted for {} ms, dropping the link ({})",
                        self.limits.disconnect_ms,
                        strikes
                    );
                    if !self.post_quirk(QuirkOp::WatchDisconnect) {
                        log!(self, "watchdog: disconnect not queued");
                    }
                    false
                } else {
                    // The links we reconnected after the last drops were stuck too: the stack's own
                    // state is bad.
                    true
                }
            }
            WatchAction::Restart => true,
            WatchAction::None => false,
        };
        if restart {
            log!(self, "watchdog: link stuck again, restarting the firmware");
            self.send_neutral_rumble();
            self.restart_after_delay();
        }
        restart
    }

    /// L2CAP has handed every ACL buffer of the controller to this link and got none back (window 0, all of the
    /// link's quota in flight). A racy read of the stack's counters, like the watchdog's own diagnostics.
    fn controller_wedged(&self) -> bool {
        let peer = self.peer.with(|p| p.link_addr);
        let l2c = self.platform.l2c_state(peer);
        l2c.known && l2c.quota != 0 && l2c.window == 0 && l2c.sent_not_acked >= l2c.quota
    }

    /// Bluedroid's discoverability call sets or clears the limited-discoverable bit of the CoD to match the
    /// requested mode, every time the mode changes. Everything here but "limited" therefore drops 0x2000
    /// from our CoD. Put it back: the BTM copy is compared and, when it differs, rewritten (HCI Write
    /// Class of Device). Polled by the manager, because the mode change itself runs asynchronously in the
    /// BTU task and a rewrite right after the scan-mode call could come too early (F51).
    fn enforce_cod(&self) {
        let v = self.platform.scan_state();
        if v.cod == COD_VALUE {
            return;
        }
        let r = self.platform.set_cod();
        let announce = self.mgr.with(|m| {
            let first = !m.cod_announced;
            m.cod_announced = true;
            first
        });
        if announce || r.is_err() {
            // The first fix and any failure only: the mode changes would flood the log.
            let rc = r.err().map_or(0, |e| e.code as u32);
            log!(
                self,
                "cod 0x{:06X} -> 0x{:06X} (rc 0x{:x})",
                v.cod,
                COD_VALUE,
                rc
            );
        }
        let at = self.platform.now_ms().after(150);
        self.mgr.with(|m| m.cod_rescan_at = at.get());
    }

    /// The controller copies the CoD into its inquiry responses when scanning goes from off to on; a CoD
    /// written while it is scanning shows only after the next off -> on (measured: the PC read 0x000508
    /// until scan enable was cycled, then 0x002508). So after [`enforce_cod`](Self::enforce_cod)
    /// rewrote the CoD, cycle the scan enable (HCI Write Scan Enable, 0 then the value BTM holds). Both
    /// commands are queued in order, the gap with scanning off is a few ms.
    fn relatch_scan_enable(&self) {
        if self.f.standby.get() {
            return; // hidden on purpose: a cycle from a stale BTM view could switch scanning back on
        }
        let v = self.platform.scan_state();
        let scan = u8::from(v.disc_mode != 0) | (u8::from(v.conn_mode != 0) << 1);
        if scan == 0 {
            return; // not scanning: the next off -> on takes the CoD
        }
        if !self.platform.hci_command(SCAN_ENABLE, &[0])
            || !self.platform.hci_command(SCAN_ENABLE, &[scan])
        {
            log!(self, "scan enable cycle not sent");
        }
    }

    /// The stack's own view of the scan state (BTM layer), for the PC log.
    fn log_visibility(&self) {
        let v = self.platform.scan_state();
        let a = self.platform.local_addr();
        let mut line = crate::log::LogLine::new();
        {
            use core::fmt::Write as _;
            let _ = line.write_str("bd addr ");
            let _ = crate::log::write_addr(&mut line, &a);
        }
        self.send_log_line(&line);
        log!(
            self,
            "btm: disc {} inq {}/{} conn {} page {}/{} cod 0x{:06X}",
            v.disc_mode,
            v.inq_window,
            v.inq_interval,
            v.conn_mode,
            v.page_window,
            v.page_interval,
            v.cod
        );
    }

    /// Ask the controller itself (raw HCI reads) what it is doing: BTM's own view says only what was
    /// requested. Answers arrive as LOG lines `hci 0xOPCODE status 0x00: params` through
    /// [`on_hci_result`](Self::on_hci_result):
    ///
    /// - `0x0C19` Read Scan Enable (bit 0 inquiry scan, bit 1 page scan; 03 = both)
    /// - `0x0C38` Read Number of Supported IAC (the ESP32 answers 1)
    /// - `0x0C39` Read Current IAC LAP (count, then 3-byte LAPs LSB first: `33 8B 9E` = GIAC)
    /// - `0x0C23` Read Class of Device (3 bytes, LSB first: `08 25 00` = 0x002508)
    fn probe_controller(&self) {
        for op in PROBES {
            if !self.platform.hci_command(op, &[]) {
                log!(self, "hci probe 0x{:04X} not sent", op);
            }
            self.platform.delay_ms(40);
            self.drain_hci_results(); // the answer that came in during the wait
        }
    }

    /// Debug build: the persistent fake of command 0x74 and the power-manager stress of command 0x71.
    #[cfg(feature = "debug-cmds")]
    fn stress_poll(&self, t: Ms32) {
        let f = &self.f;
        let fake = f.fake_until_ms.get();
        if fake != 0 {
            if reached(t, Ms32::new(fake)) {
                f.fake_until_ms.set(0);
                log!(self, "debug: persistent fake over");
            } else if f.connected.get() {
                self.post_quirk(QuirkOp::FakePmPending);
            }
        }
        let until = f.stress_until_ms.get();
        if until != 0 && !reached(t, Ms32::new(until)) && f.connected.get() {
            let due = self.mgr.with(|m| reached(t, Ms32::new(m.stress_next)));
            if due {
                self.mgr.with(|m| {
                    m.stress_next = t.after(250).get();
                    m.stress_flip = !m.stress_flip;
                });
                self.post_quirk(QuirkOp::StressFlip);
            }
        } else if until != 0 && reached(t, Ms32::new(until)) {
            f.stress_until_ms.set(0);
            log!(self, "debug: pm stress over");
        }
    }
}
