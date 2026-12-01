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

use crate::hal::{Platform, QuirkOp, Visibility};
use crate::time::Ms32;

use super::mgr::reached;
use super::{Bridge, STATE_CONNECTING, STATE_IDLE};

/// Wait before the release of a link that is still up is tried again.
const RELEASE_RETRY_MS: u32 = 1000;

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
    /// last one.
    pub(crate) fn enter_standby(&self) {
        let f = &self.f;
        if f.wake_giveup_active.get() {
            f.wake_giveup_active.set(false);
            f.asleep.set(true);
            f.wake_req.set(false);
        }
        f.standby.set(true);
        f.standby_woken.set(false);
        f.connect_inflight.set(false);
        self.set_state(STATE_IDLE);
        let _ = self.platform.set_visibility(Visibility::Hidden);
    }

    /// Boot with a stored host and no INPUT yet (the HID app registered).
    pub(crate) fn boot_standby(&self) {
        self.enter_standby();
        log!(self, "standby: waiting for input from the PC");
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

    /// Manager context, after the disconnect request: the PC is gone, so stop paging, or release the live
    /// link, and wait in standby.
    pub(crate) fn standby_enter_poll(&self, t: Ms32) {
        let f = &self.f;
        if !self.bt_is_up() || f.forgetting.get() {
            return;
        }
        if f.standby.get() {
            if f.connected.get() {
                self.release_link(t); // still up: again, until it is gone
            }
            return;
        }
        if self.host_present() {
            return;
        }
        if f.connected.get() {
            if f.closing.get() {
                return; // a close is under way already (the Switch's sleep request, a drop)
            }
            if f.pair_link.get() && !f.streaming.get() {
                return; // pairing: the handshake runs through, the PC rule starts once it streams
            }
            log!(
                self,
                "standby: no input from the PC for {}, Switch link released",
                self.idle_text()
            );
            f.closing.set(true); // no 0x30 from now on: the watchdog sleeps, no strike, no restart
            self.enter_standby();
            f.release_tries.set(0);
            self.release_link(t);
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
    }

    /// Ask the stack to drop the ACL link of the Switch (the bond stays). The first call is at once, a
    /// link that is still up is asked again every second.
    fn release_link(&self, t: Ms32) {
        let f = &self.f;
        if f.release_tries.get() != 0 && !reached(t, Ms32::new(f.release_at_ms.get())) {
            return;
        }
        let tries = f.release_tries.inc();
        f.release_at_ms.set(t.after(RELEASE_RETRY_MS).get());
        f.closing.set(true); // no 0x30 from now on
        if tries > 1 {
            log!(self, "standby: Switch link still up, releasing it again");
        }
        if !self.post_quirk(QuirkOp::ReleaseLink) && self.platform.disconnect().is_err() {
            log!(self, "standby: Switch link could not be released");
        }
    }

    /// The stack's task: HCI Disconnect of the ACL link (the stack reports the close afterwards).
    pub(crate) fn release_link_acl(&self) {
        let peer = self.peer.with(|p| p.link_addr);
        if !self.platform.acl_disconnect(peer) {
            log!(self, "standby: ACL disconnect not sent");
        }
    }
}
