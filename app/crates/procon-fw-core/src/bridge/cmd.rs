//! COMMAND and CONFIG frames from the PC (`bt_hid_on_command`, `bt_hid_on_config`): F41, F64, F74,
//! F76, F79, F81.

use crate::hal::{Platform, QuirkOp};
use crate::log::{cfg_rejected_line, cfg_reset_line, cfg_set_line, unknown_command_line, LogLine};
use crate::rtcfg::RtCfgResult;

use procon_protocol::{CFG_GAP, CFG_RESET, CFG_SNIFF, CMD_INFO, CMD_PAIR, CMD_STATUS};

use super::Bridge;

impl<P: Platform> Bridge<P> {
    /// A COMMAND frame (link RX task).
    ///
    /// - `0x01` forget the host and pair again (ignored while a forget runs: the PC resends until the
    ///   host is gone),
    /// - `0x02` STATUS now,
    /// - `0x03` INFO now,
    /// - anything else: `command: unknown 0x..`; with the `debug-cmds` feature `0x70..0x77` are the debug
    ///   commands.
    pub fn on_command(&self, command: u8) {
        match command {
            CMD_PAIR => {
                if self.f.forgetting.get() {
                    return; // a forget is already running
                }
                log!(self, "command: forget host");
                self.f.forget_req.set(true);
                self.platform.wake_mgr();
            }
            CMD_STATUS => self.status_push(),
            CMD_INFO => {
                self.send_info();
            }
            #[cfg(feature = "debug-cmds")]
            0x70..=0x77 => self.debug_command(command),
            other => self.send_log_line(&unknown_command_line::<{ crate::log::LOG_MAX }>(other)),
        }
    }

    /// A CONFIG frame (link RX task, PROTOCOL.md 0x13): apply, answer with the exact LOG text the app
    /// parses, end a back-off when the gap changed, hand a policy change to the stack's task, and let
    /// the manager write NVS and the send task look again.
    pub fn on_config(&self, key: u8, value: u16) {
        let line: LogLine = match self.settings.apply(key, value) {
            RtCfgResult::Rejected => {
                self.send_log_line(&cfg_rejected_line(key));
                return;
            }
            RtCfgResult::Reset => cfg_reset_line(&self.settings.get()),
            RtCfgResult::Set => cfg_set_line(key, value),
        };
        self.send_log_line(&line);

        if key == CFG_GAP || key == CFG_RESET {
            self.backoff_reset(); // also ends a back-off that had raised the gap
        }
        if key == CFG_SNIFF || key == CFG_RESET {
            self.sniff_forget("the setting changed"); // what auto learned is not carried over
            self.sniff_config_changed(); // a link already in a long sniff is judged now
                                         // The stack's task writes the default link policy and changes the live link (not this
                                         // task). If the message cannot be queued (Bluetooth is not up yet, or the start failed: there
                                         // is no stack task to post to) the change still applies at the next OPEN.
            if !self.post_quirk(QuirkOp::ApplyPolicy) {
                log!(
                    self,
                    "sniff policy change not queued: applies at the next connection"
                );
            }
        }
        self.platform.wake_mgr(); // the manager writes NVS
        self.platform.wake_send(); // mode / gap changed: look again
    }

    /// Debug build commands 0x70..0x77 (F81). The numbers and texts are the C ones.
    #[cfg(feature = "debug-cmds")]
    fn debug_command(&self, command: u8) {
        use crate::time::Ms32;
        let f = &self.f;
        let now = self.platform.now_ms();
        let after = |ms: u32| -> Ms32 { now.after(ms) };
        match command {
            0x70 => {
                // close the link now (a plain disconnect: we page the Switch again)
                log!(self, "debug: disconnect now");
                f.disconnect_req.set(true);
                self.platform.wake_mgr();
            }
            0x77 => {
                // terminate the ACL link abruptly, as the Switch does (no HID disconnect first)
                log!(self, "debug: raw ACL disconnect");
                self.post_quirk(QuirkOp::WatchDisconnect);
            }
            0x75 => {
                log!(self, "debug: setting the HID congested flag");
                self.post_quirk(QuirkOp::SetCongested);
            }
            0x76 => {
                let off = !f.debug_no_flag_fix.get();
                f.debug_no_flag_fix.set(off);
                log!(
                    self,
                    "debug: stale-flag fixes {}",
                    if off { "OFF" } else { "on" }
                );
            }
            0x74 => {
                // keep faking it for 40 s: the repair never lasts
                log!(self, "debug: persistent fake for 40 s");
                f.fake_until_ms.set(after(40_000).get());
                self.platform.wake_mgr();
            }
            0x73 => {
                // fake a power manager stuck in "pending" (what the watchdog repairs)
                log!(self, "debug: faking a stuck power manager");
                self.post_quirk(QuirkOp::FakePmPending);
            }
            0x72 => {
                // close the link and wait for the Switch to page us (20 s)
                log!(self, "debug: disconnect now, no paging for 20 s");
                f.nopage_until_ms.set(after(20_000).get());
                f.disconnect_req.set(true);
                self.platform.wake_mgr();
            }
            _ => {
                // 0x71: power-manager stress, see `stress_poll`
                log!(self, "debug: pm stress for 20 s");
                f.stress_until_ms.set(after(20_000).get());
                self.mgr.with(|m| m.stress_next = 0);
                self.platform.wake_mgr();
            }
        }
    }
}
