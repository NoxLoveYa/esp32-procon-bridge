//! Events of the Bluetooth stack: the HID device layer and GAP (`hidd_cb`, `gap_cb`, `handle_output`):
//! F32, F39, F43, F55, F56, F58, F59, F63, F70, F71, F73, F75, F77.

use core::fmt::Write as _;

use procon_protocol::T_RUMBLE;

use crate::hal::{hidd_status, report_type, GapEvent, HandshakeRsp, HidEvent, Platform};
use crate::log::{write_addr, LogLine};

use super::state::HciResult;
use super::Bridge;

impl<P: Platform> Bridge<P> {
    /// An event of the HID device layer. Bluetooth task (BTC). The platform answers INIT with the app
    /// registration, and REGISTER_APP success with the class of device and SDP set-up, before calling
    /// this; see [`HidEvent`].
    pub fn on_hid_event(&self, ev: HidEvent<'_>) {
        let f = &self.f;
        match ev {
            HidEvent::Init { status } => {
                if status != hidd_status::SUCCESS {
                    log!(self, "hid init failed {}", status);
                }
            }

            HidEvent::RegisterApp { status } => {
                if status != hidd_status::SUCCESS {
                    log!(self, "hid register app failed {}", status);
                    return;
                }
                // The DM is up (it set its own default policy on enable): override it.
                self.apply_default_link_policy();
                if f.have_host.get() && !self.host_present() {
                    // Nothing pages the Switch until the PC streams INPUT. The manager is already
                    // running and is the only task that enters standby: ask it to.
                    f.boot_req.set(true);
                } else if f.have_host.get() {
                    let host = self.peer.with(|p| p.host);
                    let mut line = LogLine::new();
                    let _ = line.write_str("reconnect to stored host ");
                    let _ = write_addr(&mut line, &host);
                    self.send_log_line(&line);
                    self.enter_connecting(300);
                } else {
                    self.enter_pairing();
                }
                // Last: from here the manager repairs an idle firmware that no task owns.
                f.registered.set(true);
                self.platform.wake_mgr();
            }

            HidEvent::Open { status, conn, addr } => {
                use crate::hal::ConnState;
                if status != hidd_status::BUSY {
                    f.busy_fails.set(0); // the restart needs BUSY failures in a row
                }
                if status == hidd_status::SUCCESS && conn == ConnState::Connected {
                    self.on_connected(addr);
                    // A flag the stack kept from the previous link would refuse every send.
                    if self.flag_fix_on() && self.platform.clear_congested() {
                        log!(self, "hid: stale congested flag cleared at connect");
                    }
                    // The link and BTA's record of it exist now: clear sniff there when it is refused.
                    // Here, in the BTC task, never from core 1.
                    self.apply_peer_sniff_policy();
                } else if status == hidd_status::SUCCESS && conn == ConnState::Connecting {
                    // attempt in progress
                } else {
                    if status == hidd_status::BUSY {
                        f.busy_fails.inc();
                    }
                    let fails = f.connect_fails.get();
                    if fails < 3 || fails.is_multiple_of(10) {
                        log!(self, "connect failed (status {})", status);
                    }
                    if !f.connected.get() {
                        self.on_disconnected();
                    }
                }
            }

            HidEvent::Close { conn } => {
                f.closing.set(true); // the link is going or gone: stop the stream before anything else
                if conn == crate::hal::ConnState::Disconnected {
                    if self.flag_fix_on() {
                        // The next connection is ours: start from clean flags.
                        self.platform.reset_hid_flags_if_idle();
                    }
                    self.on_disconnected();
                }
            }

            HidEvent::SendReport {
                status,
                reason,
                report_type: rtype,
                report_id,
            } => {
                // Every send call has exactly one event, in call order. A send refused early in the
                // BTC task (BUSY, not initialised) reports report_type 0 instead of INPUT, so the
                // timing queue is advanced for every event; only INPUT events drive the back-off.
                let ok = status == hidd_status::SUCCESS;
                if !ok {
                    f.last_refusal
                        .set(((status as u32) << 16) | (u32::from(reason) << 8) | u32::from(rtype));
                }
                let done = self.on_send_complete(report_id, ok);
                if rtype == report_type::INPUT && f.connected.get() {
                    self.note_send_result(ok, &done);
                }
            }

            HidEvent::IntrData { report_id, data } => self.handle_output(report_id, data),

            HidEvent::SetReport {
                report_type: rtype,
                report_id,
                data,
            } => {
                if rtype == report_type::OUTPUT {
                    self.handle_output(report_id, data);
                }
                self.platform.handshake(HandshakeRsp::Success);
            }

            HidEvent::GetReport {
                report_type: rtype,
                report_id,
            } => {
                if rtype == report_type::INPUT && report_id == 0x30 {
                    self.answer_get_report();
                } else {
                    self.platform.handshake(HandshakeRsp::InvalidReportId);
                }
            }

            HidEvent::VcUnplug { status } => {
                f.closing.set(true);
                if f.forgetting.get() {
                    if status == hidd_status::SUCCESS {
                        f.vc_unplug_done.set(true);
                    } else {
                        f.vc_unplug_failed.set(true);
                    }
                } else {
                    // The Switch removed us (virtual cable unplug): forget it and wait to be paired again.
                    f.connected.set(false);
                    f.streaming.set(false);
                    f.host_gone_req.set(true);
                }
                self.platform.wake_mgr();
            }
        }
    }

    /// An event of the GAP layer. Bluetooth task (BTC).
    pub fn on_gap_event(&self, ev: GapEvent) {
        let f = &self.f;
        match ev {
            GapEvent::AuthComplete { status, addr } => {
                if status == 0 {
                    log!(self, "auth ok");
                    f.auth_fails.set(0);
                } else {
                    log!(self, "auth failed, status {}", status);
                    // Three failed authentications against the stored Switch in a row: it forgot us.
                    let stored = f.have_host.get()
                        && !f.connected.get()
                        && self.peer.with(|p| p.host == addr);
                    if stored && f.auth_fails.inc() >= 3 {
                        log!(self, "stored Switch keeps refusing our key, forgetting it");
                        f.forget_req.set(true);
                        self.platform.wake_mgr();
                    }
                }
            }

            GapEvent::ModeChange { sniff, interval } => {
                // Reported in STATS: the sniff interval in 0.625 ms slots, 0 in every other mode.
                let was = f.sniff_interval.get();
                let was_sniff = was != 0;
                f.sniff_interval
                    .set(if sniff { u32::from(interval) } else { 0 });
                if !sniff && was_sniff {
                    self.sniff_pace_hold(was); // the Switch puts the link back into sniff within a second
                }
                if sniff {
                    // Counted, and logged once a second when the count changed (status task): sniff
                    // can come and go many times a second, so there is no line per change. "Forced"
                    // only when sniff was entered although the policy was cleared on this link.
                    f.sniff_entries.inc();
                    if self.settings.allow_sniff() != crate::rtcfg::SNIFF_ALLOW
                        && self.peer.with(|p| p.sniff_cleared)
                    {
                        f.sniff_forced.set(true);
                    }
                    // Reports sent right after the link enters sniff mode get lost or congest. Hold for
                    // the first entry of a connection only, and only before streaming started; later
                    // entries (BTA asks again after every report) would stall the stream over and over.
                    if !f.pause_done.get() && !f.streaming.get() {
                        f.pause_done.set(true);
                        let start = self.platform.now_ms();
                        f.pause_start_ms.set(start.get());
                        f.pause_active.set(true);
                        f.hold_until_ms
                            .set(start.after(self.cfg.tunables.sniff_pause_ms).get());
                    }
                }
                // After the counters: auto may undo the clear of the policy on this link.
                self.sniff_mode_changed(sniff, was_sniff, u32::from(interval));
            }

            GapEvent::AclConnected { ok, addr } => {
                // A bonded Switch that reconnects authenticates us with the stored key; mark that link
                // like a fresh pairing (the SSP case is handled by the BTM hook) so the stack does not
                // re-authenticate before the control channel. Only the stored host: a stranger keeps
                // the stack's full check.
                if ok && f.have_host.get() && self.peer.with(|p| p.host == addr) {
                    self.platform.mark_peer_authenticated(addr);
                }
            }

            GapEvent::AclDisconnected { reason } => {
                log!(self, "acl disconnected, reason 0x{:02X}", reason);
                self.sniff_acl_ended(reason);
            }
        }
    }

    /// The controller's answer to a probe sent with
    /// [`StackQuirks::hci_command`](crate::hal::StackQuirks::hci_command) (a Bluedroid task, `hciT`, whose
    /// stack is small): it only queues the answer and wakes the manager. The manager prints
    /// `hci 0xOPCODE status 0xSS: ..` with the first 12 parameter bytes in hex, each followed by a space
    /// (F52), in [`drain_hci_results`](Self::drain_hci_results). The C firmware formatted on `hciT`.
    pub fn on_hci_result(&self, opcode: u16, status: u8, params: &[u8]) {
        if opcode == super::mgr::SCAN_ENABLE {
            return; // the scan-enable cycle (relatch_scan_enable): the C firmware sent it with no callback
        }
        let r = HciResult::new(opcode, status, params);
        if self.hci.with(|q| q.push(r)) {
            self.platform.wake_mgr();
        }
    }

    /// Manager context: print the queued answers of the controller (see [`on_hci_result`](Self::on_hci_result)).
    pub(crate) fn drain_hci_results(&self) {
        while let Some(r) = self.hci.with(|q| q.pop()) {
            let mut line = LogLine::new();
            let _ = write!(line, "hci 0x{:04X} status 0x{:02X}: ", r.opcode, r.status);
            for b in r.params() {
                let _ = write!(line, "{b:02X} ");
            }
            self.send_log_line(&line);
        }
    }

    /// An output report from the Switch (interrupt channel or SET_REPORT): the emulated controller
    /// answers it, and what it decided goes out (`handle_output`).
    fn handle_output(&self, report_id: u8, data: &[u8]) {
        let f = &self.f;
        let (input, _, _) = self.input_snapshot(false);
        let timer = self.timer_byte();
        let now_ms = self.platform.now_ms();
        let handled = self.pro.with(|p| {
            p.as_mut().map(|pro| {
                let res = pro.handle_output(report_id, data, &input, timer, now_ms);
                (res, pro.player_lights)
            })
        });
        let Some((res, lights)) = handled else {
            return; // Bluetooth is not up: cannot happen
        };
        f.lights.set(lights);

        if res.has_reply && f.connected.get() {
            let _ = self.send_input_report(res.reply_id, &res.reply, self.platform.micros());
        }
        if res.rumble_changed {
            self.platform.send(T_RUMBLE, &res.rumble);
        }
        if res.lights_changed {
            self.status_push();
        }
        if res.request_disconnect {
            f.closing.set(true); // from now on no 0x30 goes out: a send must not page the Switch again
            f.sleep_requested.set(true); // the drop that follows leaves us idle, not reconnecting
            f.disconnect_req.set(true);
            self.platform.wake_mgr();
        }
        if let Some(sub) = res.subcommand {
            if f.sub_logged.get() < self.cfg.tunables.mgr_subcommand_log_limit {
                f.sub_logged.inc();
                match data.get(10..15) {
                    Some(&[a0, a1, a2, a3, n]) if sub == 0x10 => {
                        log!(
                            self,
                            "sub 0x10 spi read {a3:02X}{a2:02X}{a1:02X}{a0:02X} len {n}"
                        );
                    }
                    _ => log!(self, "sub 0x{:02X}", sub),
                }
            }
        }
    }

    /// GET_REPORT 0x30: a full report with the nominal elapsed time (F32).
    fn answer_get_report(&self) {
        let (input, _, _) = self.input_snapshot(false);
        let nominal_ms = if self.f.streaming.get() {
            self.f.gap_ms.get()
        } else {
            self.cfg.tunables.handshake_interval_ms
        };
        let timer = self.timer_byte();
        let gyro_mode = self.settings.gyro_mode() as u8;
        let body = self.pro.with(|p| {
            p.as_ref().map(|pro| {
                let mut body = [0u8; 48];
                pro.build_full(
                    &input,
                    timer,
                    nominal_ms.wrapping_mul(1000),
                    gyro_mode,
                    &mut body,
                );
                body
            })
        });
        if let Some(body) = body {
            if !self.f.closing.get() {
                // Queued like every send: its event is in order.
                let _ = self.send_input_report(0x30, &body, self.platform.micros());
            }
        }
    }
}
