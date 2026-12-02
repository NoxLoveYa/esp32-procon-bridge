//! `StackQuirks` over the C shim (docs/V2-DESIGN.md 3.3, F54-F55, F57, F60-F62, F66, F81): one stack
//! operation per method, no decisions. The BTC-task operations the bridge posts come back through
//! [`run_code`]; the controller's answer to a raw HCI command through [`on_hci_result`].

use procon_fw_core::hal::{HidState, L2cState, PmState, QuirkOp, ScanState, StackQuirks};

use crate::app::BRIDGE;
use crate::bt::bluedroid::ffi;
use crate::platform::Esp;

/// The number a [`QuirkOp`] travels as through `shim_run` (an integer, no box).
const fn op_code(op: QuirkOp) -> usize {
    match op {
        QuirkOp::ApplyPolicy => 0,
        QuirkOp::EnforceSniff => 1,
        QuirkOp::WatchRepair => 2,
        QuirkOp::WatchDisconnect => 3,
        QuirkOp::ResetHidFlags => 4,
        QuirkOp::ReleaseLink => 8,
        #[cfg(feature = "debug-log")]
        QuirkOp::SetCongested => 5,
        #[cfg(feature = "debug-log")]
        QuirkOp::FakePmPending => 6,
        #[cfg(feature = "debug-log")]
        QuirkOp::StressFlip => 7,
    }
}

const fn op_from_code(code: usize) -> Option<QuirkOp> {
    Some(match code {
        0 => QuirkOp::ApplyPolicy,
        1 => QuirkOp::EnforceSniff,
        2 => QuirkOp::WatchRepair,
        3 => QuirkOp::WatchDisconnect,
        4 => QuirkOp::ResetHidFlags,
        8 => QuirkOp::ReleaseLink,
        #[cfg(feature = "debug-log")]
        5 => QuirkOp::SetCongested,
        #[cfg(feature = "debug-log")]
        6 => QuirkOp::FakePmPending,
        #[cfg(feature = "debug-log")]
        7 => QuirkOp::StressFlip,
        _ => return None,
    })
}

/// The BTC-task side of [`StackQuirks::post`]: run the operation in the bridge.
pub fn run_code(code: usize) {
    if let Some(op) = op_from_code(code) {
        BRIDGE.run_quirk(op);
    }
}

/// The controller's answer to a raw HCI command (`hciT`, 2560 bytes of stack): the bridge only queues it; the
/// manager task formats and sends the LOG line.
pub fn on_hci_result(opcode: u16, status: u8, params: &[u8]) {
    BRIDGE.on_hci_result(opcode, status, params);
}

impl StackQuirks for Esp {
    fn post(&self, op: QuirkOp) -> bool {
        // No BTC thread before `esp_bluedroid_enable` (or after a failed start): posting would abort.
        ffi::bluedroid_enabled() && ffi::post_quirk(op_code(op))
    }

    fn set_default_policy(&self, policy: u16) {
        ffi::set_default_policy(policy);
    }

    fn set_peer_sniff(&self, allow: bool, peer: [u8; 6]) {
        ffi::set_peer_sniff(allow, &peer);
    }

    fn pm_quiet(&self, peer: [u8; 6]) -> bool {
        ffi::pm_quiet(&peer)
    }

    fn pm_state(&self, peer: [u8; 6]) -> PmState {
        ffi::pm_state(&peer)
    }

    fn force_active(&self, peer: [u8; 6]) -> bool {
        ffi::force_active(&peer)
    }

    fn clear_congested(&self) -> bool {
        ffi::hid_clear_congested()
    }

    fn hid_state(&self) -> HidState {
        ffi::hid_state()
    }

    fn l2c_state(&self, peer: [u8; 6]) -> L2cState {
        ffi::l2c_state(&peer)
    }

    fn reset_hid_flags_if_idle(&self) -> bool {
        ffi::hid_reset_flags_if_idle()
    }

    fn pm_repair(&self, peer: [u8; 6]) -> bool {
        ffi::pm_repair(&peer)
    }

    fn acl_disconnect(&self, peer: [u8; 6]) -> bool {
        ffi::acl_disconnect(&peer)
    }

    fn mark_peer_authenticated(&self, peer: [u8; 6]) {
        ffi::mark_peer_authenticated(&peer);
    }

    fn hci_command(&self, opcode: u16, params: &[u8]) -> bool {
        ffi::hci_command(opcode, params)
    }

    fn scan_state(&self) -> ScanState {
        ffi::read_visibility()
    }

    #[cfg(feature = "debug-log")]
    fn debug_set_congested(&self) {
        ffi::debug_set_congested();
    }

    #[cfg(feature = "debug-log")]
    fn debug_pm_pending(&self, peer: [u8; 6]) {
        ffi::debug_pm_pending(&peer);
    }
}
