//! Host presence and standby: the Switch sees this controller only while the PC streams INPUT.
//!
//! The PC is **present** while an INPUT frame arrived within `host_idle_ms` (the app sends INPUT only
//! while a controller is connected and the bridge runs, so closing the app stops it). With the PC absent
//! the firmware is in **standby**: neither paging the stored Switch nor connectable or discoverable,
//! STATUS 0. A live link is released with an ACL disconnect (no virtual-cable unplug: the bond stays).
//! Pairing mode ignores presence, and so does the pairing link until it has streamed once. A Switch that
//! slept (`sub 0x06`) still needs a button press: the standby of an asleep firmware keeps `asleep`.
//!
//! `host_idle_ms = 0` switches the rule off: the PC counts as always present (firmware 0.4.0).
//!
//! # Who writes what
//!
//! The manager task is the only one that enters and leaves standby (`standby`, and the STATUS and scan
//! mode that go with it). The stack's task (BTC, another core) reads `standby` and, when it is set, leaves
//! the state alone: `on_disconnected` only resets its counters, `on_connected` releases the link at once
//! instead of starting the handshake. Every transition that crosses a task boundary can still be
//! interleaved with the other task's, so each pass of the manager also repairs what a crossing left
//! behind: a standby whose state or scan mode is wrong ([`standby_enter_poll`](Bridge::standby_enter_poll))
//! and an idle firmware that no task owns ([`standby_repair_poll`](Bridge::standby_repair_poll)).

use crate::hal::{Platform, QuirkOp, Visibility};
use crate::time::Ms32;

use super::mgr::reached;
use super::{Bridge, STATE_CONNECTING, STATE_IDLE};

/// Wait before the release of a link that is still up is tried again.
const RELEASE_RETRY_MS: u32 = 1000;
/// Tries after which the HID layer is asked to close the link as well (the ACL disconnect alone did not do it).
const RELEASE_HID_CLOSE_TRIES: u32 = 3;
/// A link that is still up this long after the first try is not going to drop: restart (the bond is in NVS,
/// the boot path reconnects once the PC streams).
const RELEASE_GIVE_UP_MS: u32 = 10_000;
/// The same, when the stack has no ACL record to disconnect. Short, but not zero: a close that is already
/// on its way must win.
const RELEASE_NO_ACL_MS: u32 = 2000;

/// A time in ms, written `2 s` when it is whole seconds and `500 ms` otherwise.
struct IdleText(u32);

impl core::fmt::Display for IdleText {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.0 != 0 && self.0.is_multiple_of(1000) {
            write!(f, "{} s", self.0 / 1000)
        } else {
            write!(f, "{} ms", self.0)
        }
    }
}

impl<P: Platform> Bridge<P> {
    /// The PC is present: an INPUT frame arrived within `host_idle_ms`, or the rule is off (0).
    pub fn host_present(&self) -> bool {
        let idle = self.cfg.tunables.host_idle_ms;
        if idle == 0 {
            return true;
        }
        let now = self.platform.micros();
        let limit = i64::from(idle) * 1000;
        self.input
            .with(|s| s.valid && now.wrapping_sub(s.arrival_us) < limit)
    }

    /// Standby: the Switch is not paged and cannot connect, STATUS 0.
    pub fn is_standby(&self) -> bool {
        self.f.standby.get()
    }

    /// `host_idle_ms` as the LOG lines say it: `2 s`, or `500 ms` when it is not whole seconds.
    fn idle_text(&self) -> IdleText {
        IdleText(self.cfg.tunables.host_idle_ms)
    }

    /// Stop paging and hide (STATUS 0, not connectable, not discoverable). An asleep firmware stays asleep,
    /// and so does one whose wake-up attempt is under way: the button press that started it was the
    /// last one. Manager context only.
    pub(crate) fn enter_standby(&self) {
        let f = &self.f;
        // First: from now on the stack's task leaves the state to the manager.
        f.standby.set(true);
        if f.wake_giveup_active.get() {
            f.wake_giveup_active.set(false);
            f.asleep.set(true);
            f.wake_req.set(false);
        }
        f.standby_woken.set(false);
        f.connect_inflight.set(false);
        f.watch_strikes.set(0); // a strike of the link before does not count against the next one
        self.sniff_forget("the PC released the link"); // the audio that needed the air time may be gone
        self.set_state(STATE_IDLE);
        self.hide();
        // The controller's own answer (`hci 0x0C19`, scan enable 00) is the proof it is not connectable.
        let at = self.platform.now_ms().after(500);
        f.log_cod_at_ms.set(at.get());
    }

    /// Not connectable, not discoverable.
    fn hide(&self) {
        if let Err(e) = self.platform.set_visibility(Visibility::Hidden) {
            log!(
                self,
                "standby: set_scan_mode(hidden) failed 0x{:x}",
                e.code as u32
            );
        }
    }

    /// Manager context, before the wake-up: INPUT is back and the link is down, so leave standby.
    pub(crate) fn standby_leave_poll(&self) {
        let f = &self.f;
        if !f.standby.get() || f.connected.get() || f.forgetting.get() || !self.host_present() {
            return;
        }
        f.standby.set(false);
        f.standby_woken.set(false);
        if f.asleep.get() {
            // The Switch went to sleep before: only a button press pages it.
            let _ = self.platform.set_visibility(Visibility::Connectable);
            log!(
                self,
                "input from the PC: Switch asleep, idle until a button is pressed"
            );
        } else if f.have_host.get() {
            log!(self, "input from the PC: connecting to the Switch");
            self.enter_connecting(0);
        } else {
            self.enter_pairing();
        }
    }

    /// Manager context: the HID app registered with a stored host (the stack's task asked for it with
    /// `boot_req`), or an idle firmware that no task owns. Standby, or paging when the PC is present.
    ///
    /// Idle with a stored host, no link, not asleep, not in standby and not forgetting is not a state any
    /// event leaves on purpose: it is what a transition leaves when the other task's write lands last.
    pub(crate) fn standby_repair_poll(&self) {
        let f = &self.f;
        let boot = f.boot_req.get();
        if !f.registered.get()
            || !self.bt_is_up()
            || f.connected.get()
            || f.forgetting.get()
            || f.asleep.get()
            || f.standby.get()
            || !f.have_host.get()
            || f.state.get() != STATE_IDLE
        {
            return;
        }
        f.boot_req.set(false);
        if self.host_present() {
            log!(self, "input from the PC: connecting to the Switch");
            self.enter_connecting(0);
        } else if boot {
            self.enter_standby();
            log!(self, "standby: waiting for input from the PC");
        } else {
            self.enter_standby();
            log!(self, "standby: idle without a reason, back to standby");
        }
    }

    /// Manager context, after the disconnect request: the PC is gone, so stop paging, or release the live
    /// link, and wait in standby. Returns `true` when it restarted the firmware.
    pub(crate) fn standby_enter_poll(&self, t: Ms32) -> bool {
        let f = &self.f;
        if !self.bt_is_up() || f.forgetting.get() {
            return false;
        }
        if f.standby.get() {
            if f.connected.get() {
                return self.release_link(t); // still up: again, until it is gone
            }
            // The stack's task may have written over the state or the scan mode while it dropped or
            // answered a link: the standby is the manager's to keep.
            let v = self.platform.scan_state();
            if f.state.get() != STATE_IDLE || v.conn_mode != 0 || v.disc_mode != 0 {
                self.set_state(STATE_IDLE);
                self.hide();
            }
            return false;
        }
        if self.host_present() {
            return false;
        }
        if f.connected.get() {
            if f.closing.get() {
                return false; // a close is under way already (the Switch's sleep request, a drop)
            }
            if f.pair_link.get() && !f.streaming.get() {
                return false; // pairing: the handshake runs through, the PC rule starts once it streams
            }
            log!(
                self,
                "standby: no input from the PC for {}, Switch link released",
                self.idle_text()
            );
            f.closing.set(true); // no 0x30 from now on: the watchdog sleeps, no strike, no restart
            self.enter_standby();
            f.release_tries.set(0);
            return self.release_link(t);
        } else if f.state.get() == STATE_CONNECTING
            || (f.state.get() == STATE_IDLE && f.asleep.get())
        {
            log!(
                self,
                "standby: no input from the PC for {}, not paging the Switch",
                self.idle_text()
            );
            self.enter_standby();
        }
        false
    }

    /// A link came up while the firmware is in standby (a page that the Switch answered after the PC left,
    /// or the Switch paging first): nobody asked for it. The stack's task, in `on_connected`, before it
    /// is announced: no stream, no STATUS 3, and the release starts at once.
    ///
    /// The ACL disconnect runs right here: this is the task it has to run in, and posting to its own queue
    /// would block it for good if the queue were full (the stack's post has no timeout). The manager owns
    /// the retries from the second try on.
    pub(crate) fn release_unwanted_link(&self) {
        let f = &self.f;
        log!(
            self,
            "standby: Switch link opened while the PC is absent, releasing it"
        );
        let t = self.platform.now_ms();
        f.closing.set(true);
        f.release_no_acl.set(false);
        f.release_since_ms.set(t.get());
        f.release_at_ms.set(t.after(RELEASE_RETRY_MS).get());
        f.release_tries.set(1);
        self.release_link_acl();
    }

    /// Ask the stack to drop the ACL link of the Switch (the bond stays). The first call is at once, a
    /// link that is still up is asked again every second; from the third try the HID layer is asked to close
    /// it too, and one that will not drop at all restarts the firmware. Returns `true` when it did.
    fn release_link(&self, t: Ms32) -> bool {
        let f = &self.f;
        let tries = f.release_tries.get();
        if tries == 0 {
            f.release_since_ms.set(t.get());
            f.release_no_acl.set(false);
        } else {
            let waited = t.wrapping_since(Ms32::new(f.release_since_ms.get()));
            let limit = if f.release_no_acl.get() {
                RELEASE_NO_ACL_MS
            } else {
                RELEASE_GIVE_UP_MS
            };
            if waited >= limit {
                log!(
                    self,
                    "standby: Switch link still up after {} s, restarting the firmware",
                    waited / 1000
                );
                self.restart_after_delay();
                return true;
            }
            if !reached(t, Ms32::new(f.release_at_ms.get())) {
                return false;
            }
        }
        let tries = f.release_tries.inc();
        f.release_at_ms.set(t.after(RELEASE_RETRY_MS).get());
        f.closing.set(true); // no 0x30 from now on
        if tries == 2 {
            log!(self, "standby: Switch link still up, releasing it again");
        } else if tries == RELEASE_HID_CLOSE_TRIES {
            log!(
                self,
                "standby: Switch link still up, closing the HID link as well"
            );
        } else if tries > RELEASE_HID_CLOSE_TRIES && tries.is_multiple_of(5) {
            log!(self, "standby: Switch link still up after {} tries", tries);
        }
        let queued = self.post_quirk(QuirkOp::ReleaseLink);
        // No ACL record to disconnect: the HID layer's own close is the one way left.
        if tries >= RELEASE_HID_CLOSE_TRIES || !queued || f.release_no_acl.get() {
            let closed = self.platform.disconnect().is_ok();
            if !queued && !closed && (tries == 1 || tries.is_multiple_of(5)) {
                log!(self, "standby: Switch link could not be released");
            }
        }
        false
    }

    /// The stack's task: HCI Disconnect of the ACL link (the stack reports the close afterwards).
    pub(crate) fn release_link_acl(&self) {
        let peer = self.peer.with(|p| p.link_addr);
        if !self.platform.acl_disconnect(peer) {
            // No ACL record: the stack does not hold the link the HID layer believes in. The manager
            // gives the close that may be on its way a moment, then restarts.
            self.f.release_no_acl.set(true);
            log!(self, "standby: ACL disconnect not sent");
        }
    }
}

#[cfg(test)]
mod tests {
    //! The safety net of [`Bridge::standby_repair_poll`]: the state an interleaving of the two cores can
    //! leave (idle, a stored host, no link, neither asleep nor in standby) is not reachable through the
    //! public API in one thread, so the test writes it.

    use crate::bridge::{STATE_CONNECTING, STATE_IDLE};
    use crate::testkit::{Call, Sim, SWITCH_ADDR};

    const MS: i64 = 1000;

    /// A registered firmware in standby whose `standby` flag the other core cleared after the manager had
    /// set the state: idle, nobody owns it.
    fn stranded() -> Sim {
        let mut s = Sim::standby();
        s.p().store.put_addr("host", SWITCH_ADDR);
        s.boot();
        s.run_for_ms(1_000);
        assert!(s.bridge.is_standby() && s.bridge.state() == STATE_IDLE);
        s.bridge.f.standby.set(false);
        s
    }

    #[test]
    fn a_stranded_idle_firmware_goes_back_to_standby_when_the_pc_is_absent() {
        let mut s = stranded();
        s.run_for_ms(300);
        assert!(s.bridge.is_standby());
        assert_eq!(s.bridge.state(), STATE_IDLE);
        assert!(s
            .logs()
            .iter()
            .any(|l| l == "standby: idle without a reason, back to standby"));
        // Once, not on every pass.
        s.run_for_ms(5_000);
        assert_eq!(
            s.logs()
                .iter()
                .filter(|l| l.starts_with("standby: idle without"))
                .count(),
            1
        );
    }

    #[test]
    fn a_stranded_idle_firmware_pages_the_switch_when_the_pc_is_present() {
        let mut s = stranded();
        let t = s.now();
        s.pad(t + MS, t + 10_000 * MS, 4 * MS, 0);
        s.run_for_ms(500);
        assert!(!s.bridge.is_standby());
        assert_ne!(s.bridge.state(), STATE_IDLE);
        assert!(
            s.bridge.state() == STATE_CONNECTING || s.bridge.is_connected(),
            "state {}",
            s.bridge.state()
        );
        assert_eq!(
            s.p().calls_where(|c| matches!(c, Call::Connect(_))).len(),
            1
        );
    }

    #[test]
    fn an_asleep_firmware_with_the_pc_present_is_left_alone() {
        let mut s = stranded();
        s.bridge.f.asleep.set(true);
        let t = s.now();
        s.pad(t + MS, t + 10_000 * MS, 4 * MS, 0);
        s.run_for_ms(2_000);
        assert!(
            !s.bridge.is_standby(),
            "asleep and idle is a state of its own"
        );
        assert_eq!(s.bridge.state(), STATE_IDLE);
        assert_eq!(
            s.p().calls_where(|c| matches!(c, Call::Connect(_))).len(),
            0
        );
        assert!(!s
            .logs()
            .iter()
            .any(|l| l.starts_with("standby: idle without")));
    }
}
