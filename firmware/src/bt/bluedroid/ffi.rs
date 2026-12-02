//! The Bluetooth FFI boundary (docs/V2-DESIGN.md 3.3, 3.4): safe wrappers over the C shim
//! `procon_bt_shim` (`components/procon_bt_shim`, bindings in `esp_idf_sys::shim`) and over the raw Bluedroid
//! bindings of esp-idf-sys (`esp_bt_*`, `esp_hidd_api.h`, `esp_sdp_api.h`). This file and
//! `platform/espidf/*` are the only places with `unsafe`.
//!
//! The shim holds every stack operation that needs Bluedroid's private structs, compiled against the exact
//! IDF headers. The wrappers keep its semantics (see `include/procon_bt_shim.h` for what each call does and
//! which task may call it) and hand out plain Rust values: no raw pointers, no C structs. No project logic
//! here: timing, retries and decisions belong to the bridge core.
//!
//! The three C callbacks of the stack (`hidd_cb`, `gap_cb`, `sdp_cb`) and the two trampolines (`shim_run`,
//! the raw HCI answer) are defined here. Each copies what it needs out of the C union or buffer into a safe
//! value on the stack, then calls the safe handler of its module (`hidd`, `gap`, `sdp`, `quirks`). Nothing
//! is allocated, and nothing blocks (docs/V2-DESIGN.md 3.4, 3.7).

#![allow(unsafe_code)]

use core::ffi::{c_char, c_void};
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicU32, Ordering};

use esp_idf_sys::{self as sys, esp_err_t, shim};
use procon_fw_core::hal::{
    hidd_status, report_type, ConnState, GapEvent, HidEvent, HidState, L2cState, PmState, ScanState,
};

/// A Bluetooth device address, most significant byte first (as in the `bd addr` LOG line).
pub type BdAddr = [u8; 6];

/// A function the BTC task runs: the `shim_run` trampoline. `arg` is a `usize` operation code (no boxes, no
/// captures), carried by value in the BTC message.
type BtcFn = unsafe extern "C" fn(*mut c_void);

/// Interrupt-channel data longer than this is cut and counted (docs/V2-DESIGN.md 3.4). The longest output
/// report of the Pro Controller is 0x30 (48) bytes.
const INTR_MAX: usize = 64;
/// Bonded devices `remove_all_bonds` can list in one go: `BTM_SEC_MAX_DEVICE_RECORDS` is
/// `CONFIG_BT_SMP_MAX_BONDS` (15) + `CONFIG_BT_ACL_CONNECTIONS` (7).
const MAX_BONDS: usize = 32;

/// Interrupt-channel events whose data did not fit [`INTR_MAX`] since boot.
pub static INTR_TRUNCATED: AtomicU32 = AtomicU32::new(0);

// ---- events the callbacks hand to the safe handlers ----

/// A GAP event: one the bridge decides about, or one the platform answers itself (F48).
pub enum GapRaw {
    /// For `Bridge::on_gap_event`.
    Bridge(GapEvent),
    /// SSP "Just Works" / numeric comparison: accept.
    Confirm(BdAddr),
    /// Legacy pairing PIN request: answer `0000`.
    PinRequest(BdAddr),
}

/// An SDP event.
pub enum SdpEvent {
    /// `ESP_SDP_INIT_EVT`.
    Init { status: i32 },
    /// `ESP_SDP_CREATE_RECORD_COMP_EVT`.
    RecordCreated { status: i32 },
}

// ---- BTC context: the shim's trampoline ----

/// The BTC-task trampoline of `shim_run`: the argument is the operation code `post_quirk` carried.
unsafe extern "C" fn quirk_trampoline(arg: *mut c_void) {
    super::quirks::run_code(arg as usize);
}

/// Run the quirk operation `code` later in the BTC task (core 0). `false` when the message could not be
/// queued.
pub fn post_quirk(code: usize) -> bool {
    let f: BtcFn = quirk_trampoline;
    // SAFETY: `f` is a plain function pointer and the argument is an integer carried by value: the shim never
    // dereferences it.
    unsafe { shim::shim_run(Some(f), code as *mut c_void) }
}

/// The controller's answer to a raw HCI command (`hci_command`): runs in a Bluedroid task.
unsafe extern "C" fn hci_cb(opcode: u16, status: u8, params: *const u8, len: u8) {
    let params = if params.is_null() || len == 0 {
        &[][..]
    } else {
        // SAFETY: the shim passes `len` readable bytes that stay valid during the callback.
        unsafe { core::slice::from_raw_parts(params, usize::from(len)) }
    };
    super::quirks::on_hci_result(opcode, status, params);
}

// ---- shim wrappers (the C firmware's bt_btc.h) ----

/// Allow or forbid sniff (hold, park) on the live link to `peer`. BTC task only.
pub fn set_peer_sniff(allow: bool, peer: &BdAddr) {
    // SAFETY: `peer` points to 6 readable bytes for the call.
    unsafe { shim::shim_set_peer_sniff(allow, peer.as_ptr()) }
}

/// Keep BTA's own power manager out of the power-mode changes of the link to `peer`; the controller keeps
/// accepting the peer's sniff requests. `false` when the stack has no record of the link. BTC task only.
pub fn pm_quiet(peer: &BdAddr) -> bool {
    // SAFETY: `peer` points to 6 readable bytes for the call.
    unsafe { shim::shim_pm_quiet(peer.as_ptr()) }
}

/// BTM's power-mode record of the link to `peer`. `known` is false when the link is unknown; the pending
/// handle is filled either way. Racy: diagnostics.
pub fn pm_state(peer: &BdAddr) -> PmState {
    let mut out = shim::shim_pm_t::default();
    // SAFETY: both pointers are valid for the call.
    let known = unsafe { shim::shim_pm_state(peer.as_ptr(), &mut out) };
    PmState {
        known,
        acl_handle: out.acl_handle,
        pend_handle: out.pend_handle,
        interval: out.interval,
        state: out.state,
    }
}

/// Drop a stale "command pending" marker and send HCI Exit_Sniff_Mode. BTC task only.
pub fn force_active(peer: &BdAddr) -> bool {
    // SAFETY: `peer` points to 6 readable bytes.
    unsafe { shim::shim_force_active(peer.as_ptr()) }
}

/// Clear the HID layer's stale congested flag; `true` when it was set. BTC task only.
pub fn hid_clear_congested() -> bool {
    // SAFETY: no arguments; the shim reads and writes Bluedroid's own control block.
    unsafe { shim::shim_hid_clear_congested() }
}

/// The HID device layer's connection record. Racy: diagnostics.
pub fn hid_state() -> HidState {
    let mut out = shim::shim_hid_t::default();
    // SAFETY: `out` is valid for the call.
    unsafe { shim::shim_hid_state(&mut out) };
    HidState {
        ctrl_cid: out.ctrl_cid,
        intr_cid: out.intr_cid,
        conn_flags: out.conn_flags,
        conn_state: out.conn_state,
        dev_state: out.dev_state,
    }
}

/// L2CAP's view of the link to `peer`. Racy: diagnostics.
pub fn l2c_state(peer: &BdAddr) -> L2cState {
    let mut out = shim::shim_l2c_t::default();
    // SAFETY: both pointers are valid for the call.
    let known = unsafe { shim::shim_l2c_state(peer.as_ptr(), &mut out) };
    L2cState {
        known,
        window: out.window,
        buffers: out.buffers,
        sent_not_acked: out.sent_not_acked,
        quota: out.quota,
        partial: out.partial,
        link_state: out.link_state,
    }
}

/// With no HID connection, reset the layer's per-connection flags; `true` when it did. BTC task only.
pub fn hid_reset_flags_if_idle() -> bool {
    // SAFETY: no arguments.
    unsafe { shim::shim_hid_reset_flags_if_idle() }
}

/// Repair a power manager stuck in "pending"; `true` when its state was stale. BTC task only.
pub fn pm_repair(peer: &BdAddr) -> bool {
    // SAFETY: `peer` points to 6 readable bytes.
    unsafe { shim::shim_pm_repair(peer.as_ptr()) }
}

/// HCI Disconnect of the ACL link to `peer` (reason 0x13), for a link too stuck for L2CAP to close it.
pub fn acl_disconnect(peer: &BdAddr) -> bool {
    // SAFETY: `peer` points to 6 readable bytes.
    unsafe { shim::shim_acl_disconnect(peer.as_ptr()) }
}

/// Default link policy for new ACL links. BTC task only.
pub fn set_default_policy(policy: u16) {
    // SAFETY: plain integer argument.
    unsafe { shim::shim_set_default_policy(policy) }
}

/// Tell BTM the live link to `peer` is mutually authenticated (`BTM_ACL_LEGACY_AUTH_SELF`).
pub fn mark_peer_authenticated(peer: &BdAddr) {
    // SAFETY: `peer` points to 6 readable bytes.
    unsafe { shim::shim_mark_peer_authenticated(peer.as_ptr()) }
}

/// Wrap BTM's authentication-complete callback (F54). Call once, after `esp_bluedroid_enable`.
/// `false` when BTM has no callback to wrap yet.
pub fn install_auth_complete_hook() -> bool {
    // SAFETY: no arguments.
    unsafe { shim::shim_install_auth_complete_hook() }
}

/// Send a raw HCI command; the controller's answer reaches `quirks::on_hci_result`. `false` when the command
/// could not be built (parameters longer than 255 bytes, or no buffer).
pub fn hci_command(opcode: u16, params: &[u8]) -> bool {
    let Ok(len) = u8::try_from(params.len()) else {
        return false;
    };
    let cb: shim::shim_hci_cb_t = Some(hci_cb);
    // SAFETY: `params` is valid for `len` bytes; the shim copies it before returning.
    unsafe { shim::shim_hci_command(opcode, params.as_ptr(), len, cb) }
}

/// What BTM believes the scan state and the class of device are.
pub fn read_visibility() -> ScanState {
    let mut v = shim::shim_visibility_t::default();
    // SAFETY: `v` is valid for the call.
    unsafe { shim::shim_read_visibility(&mut v) };
    ScanState {
        disc_mode: v.disc_mode,
        inq_window: v.inq_window,
        inq_interval: v.inq_interval,
        conn_mode: v.conn_mode,
        page_window: v.page_window,
        page_interval: v.page_interval,
        cod: v.cod,
    }
}

/// Debug build: set the HID layer's stale congested flag by hand. BTC task only.
#[cfg(feature = "debug-log")]
pub fn debug_set_congested() {
    // SAFETY: no arguments.
    unsafe { shim::shim_debug_set_congested() }
}

/// Debug build: fake the stuck power-manager state of `peer`. BTC task only.
#[cfg(feature = "debug-log")]
pub fn debug_pm_pending(peer: &BdAddr) {
    // SAFETY: `peer` points to 6 readable bytes.
    unsafe { shim::shim_debug_pm_pending(peer.as_ptr()) }
}

/// Debug build: create the log ring of `bytes` bytes and install the `esp_log` hook. `false` when it could not.
#[cfg(feature = "debug-log")]
pub fn debug_log_start(bytes: usize) -> bool {
    // SAFETY: plain integer argument; the shim creates the ring itself.
    unsafe { shim::shim_debug_log_start(bytes) }
}

/// Debug build: wait up to `timeout_ms` for the next log line and give it to `f`. `false` when none came.
/// One consumer only.
#[cfg(feature = "debug-log")]
pub fn debug_log_receive(timeout_ms: u32, f: impl FnOnce(&[u8])) -> bool {
    let mut len = 0usize;
    // SAFETY: `len` is valid for the call.
    let item = unsafe { shim::shim_debug_log_receive(&mut len, timeout_ms) };
    if item.is_null() {
        return false;
    }
    // SAFETY: the ring buffer holds `len` bytes at `item` until `shim_debug_log_return`, and there is one consumer.
    f(unsafe { core::slice::from_raw_parts(item.cast::<u8>(), len) });
    // SAFETY: `item` came from `shim_debug_log_receive` above and is returned once.
    unsafe { shim::shim_debug_log_return(item) };
    true
}

/// Lines the debug hook dropped because the ring was full, since start (wraps).
#[cfg(feature = "debug-log")]
pub fn debug_log_dropped() -> u32 {
    // SAFETY: no arguments.
    unsafe { shim::shim_debug_log_dropped() }
}

// ---- controller and Bluedroid bring-up (F45..F47): `esp_err_t` in, the code out ----

/// `esp_base_mac_addr_set`: the base MAC; the Bluetooth MAC is this plus 2 in the last byte (F45).
pub fn base_mac_set(mac: &BdAddr) -> esp_err_t {
    // SAFETY: `mac` points to 6 readable bytes.
    unsafe { sys::esp_base_mac_addr_set(mac.as_ptr()) }
}

/// `esp_bt_controller_mem_release(ESP_BT_MODE_BLE)`: Classic only, give the BLE memory back.
pub fn controller_release_ble_memory() -> esp_err_t {
    // SAFETY: no pointers.
    unsafe { sys::esp_bt_controller_mem_release(sys::esp_bt_mode_t_ESP_BT_MODE_BLE) }
}

/// `esp_bt_controller_init` with the build's default config (the shim: the config is a C macro).
pub fn controller_init() -> esp_err_t {
    // SAFETY: no arguments.
    unsafe { shim::shim_bt_controller_init_default() }
}

/// `esp_bt_controller_enable(ESP_BT_MODE_CLASSIC_BT)`.
pub fn controller_enable_classic() -> esp_err_t {
    // SAFETY: no pointers.
    unsafe { sys::esp_bt_controller_enable(sys::esp_bt_mode_t_ESP_BT_MODE_CLASSIC_BT) }
}

/// `esp_bt_sleep_disable`.
pub fn sleep_disable() -> esp_err_t {
    // SAFETY: no arguments.
    unsafe { sys::esp_bt_sleep_disable() }
}

/// `esp_bredr_tx_power_set(min, max)` (`esp_power_level_t` numbers).
pub fn tx_power_set(min: u32, max: u32) -> esp_err_t {
    // SAFETY: plain integers.
    unsafe { sys::esp_bredr_tx_power_set(min, max) }
}

/// `esp_bredr_tx_power_get`: `(min, max)`; both N12 (0) when the call fails, as the C initial values.
pub fn tx_power_get() -> (i32, i32) {
    let mut min = sys::esp_power_level_t_ESP_PWR_LVL_N12;
    let mut max = sys::esp_power_level_t_ESP_PWR_LVL_N12;
    // SAFETY: both pointers are valid for the call.
    let _ = unsafe { sys::esp_bredr_tx_power_get(&mut min, &mut max) };
    (min as i32, max as i32)
}

/// `ESP_PWR_LVL_P9`, printed in the `bt:` LOG line as a reference.
pub const fn tx_power_p9() -> i32 {
    sys::esp_power_level_t_ESP_PWR_LVL_P9 as i32
}

/// `esp_bluedroid_init`.
pub fn bluedroid_init() -> esp_err_t {
    // SAFETY: no arguments.
    unsafe { sys::esp_bluedroid_init() }
}

/// `esp_bluedroid_enable`.
pub fn bluedroid_enable() -> esp_err_t {
    // SAFETY: no arguments.
    unsafe { sys::esp_bluedroid_enable() }
}

/// `esp_bluedroid_get_status() == ESP_BLUEDROID_STATUS_ENABLED`: the BTC thread exists (a message posted
/// before that asserts in `osi_thread_post` and aborts the firmware).
pub fn bluedroid_enabled() -> bool {
    // SAFETY: no arguments, reads the stack's status word.
    unsafe {
        sys::esp_bluedroid_get_status() == sys::esp_bluedroid_status_t_ESP_BLUEDROID_STATUS_ENABLED
    }
}

/// The controller's own address (`esp_bt_dev_get_address`).
pub fn dev_address() -> BdAddr {
    let mut out = [0u8; 6];
    // SAFETY: the stack returns a pointer to its own 6-byte address once Bluedroid is enabled (null before).
    unsafe {
        let p = sys::esp_bt_dev_get_address();
        if !p.is_null() {
            out.copy_from_slice(core::slice::from_raw_parts(p, 6));
        }
    }
    out
}

// ---- GAP ----

/// `esp_bt_gap_register_callback(gap_cb)`.
pub fn gap_register_callback() -> esp_err_t {
    // SAFETY: `gap_cb` is a valid callback for the life of the program.
    unsafe { sys::esp_bt_gap_register_callback(Some(gap_cb)) }
}

/// `esp_bt_gap_set_device_name`.
pub fn gap_set_device_name(name: &core::ffi::CStr) -> esp_err_t {
    // SAFETY: `name` is NUL-terminated; Bluedroid copies it.
    unsafe { sys::esp_bt_gap_set_device_name(name.as_ptr()) }
}

/// Secure Simple Pairing with IO capability "none" (Just Works), what the Switch does.
pub fn gap_set_io_cap_none() -> esp_err_t {
    let mut iocap = sys::ESP_BT_IO_CAP_NONE as u8;
    // SAFETY: `iocap` is valid for the call and the stack deep-copies the one byte it reads.
    unsafe {
        sys::esp_bt_gap_set_security_param(
            sys::esp_bt_sp_param_t_ESP_BT_SP_IOCAP_MODE,
            addr_of_mut!(iocap).cast::<c_void>(),
            1,
        )
    }
}

/// `esp_bt_gap_set_scan_mode(connectable?, general discoverable? / not)` (F53). Never "limited" discoverable.
pub fn set_scan_mode(connectable: bool, general_discoverable: bool) -> esp_err_t {
    let c_mode = if connectable {
        sys::esp_bt_connection_mode_t_ESP_BT_CONNECTABLE
    } else {
        sys::esp_bt_connection_mode_t_ESP_BT_NON_CONNECTABLE
    };
    let d_mode = if general_discoverable {
        sys::esp_bt_discovery_mode_t_ESP_BT_GENERAL_DISCOVERABLE
    } else {
        sys::esp_bt_discovery_mode_t_ESP_BT_NON_DISCOVERABLE
    };
    // SAFETY: plain integers.
    unsafe { sys::esp_bt_gap_set_scan_mode(c_mode, d_mode) }
}

/// `esp_bt_gap_set_cod(service, major, minor, ESP_BT_INIT_COD)`.
pub fn gap_set_cod(service: u32, major: u32, minor: u32) -> esp_err_t {
    let mut cod = sys::esp_bt_cod_t::default();
    cod.set_service(service);
    cod.set_major(major);
    cod.set_minor(minor);
    // SAFETY: `cod` is passed by value.
    unsafe { sys::esp_bt_gap_set_cod(cod, sys::esp_bt_cod_mode_t_ESP_BT_INIT_COD) }
}

/// `esp_bt_gap_get_cod` as `service << 13 | major << 8 | minor << 2 | reserved_2`; `None` when the call fails.
pub fn gap_get_cod() -> Option<u32> {
    let mut cod = sys::esp_bt_cod_t::default();
    // SAFETY: `cod` is valid for the call.
    let err = unsafe { sys::esp_bt_gap_get_cod(&mut cod) };
    (err == sys::ESP_OK)
        .then(|| (cod.service() << 13) | (cod.major() << 8) | (cod.minor() << 2) | cod.reserved_2())
}

/// Delete every pairing key (`esp_bt_gap_remove_bond_device` for each bonded device).
pub fn gap_remove_all_bonds() {
    // SAFETY: no arguments.
    let n = unsafe { sys::esp_bt_gap_get_bond_device_num() };
    if n <= 0 {
        return;
    }
    let mut list = [[0u8; 6]; MAX_BONDS];
    let mut count = n.min(MAX_BONDS as i32);
    // SAFETY: `list` has room for `count` addresses and `count` is valid for the call.
    let err = unsafe { sys::esp_bt_gap_get_bond_device_list(&mut count, list.as_mut_ptr()) };
    if err != sys::ESP_OK {
        return;
    }
    for addr in list.iter_mut().take(usize::try_from(count).unwrap_or(0)) {
        // SAFETY: `addr` points to 6 writable bytes (the API takes a non-const pointer, it does not write).
        let _ = unsafe { sys::esp_bt_gap_remove_bond_device(addr.as_mut_ptr()) };
    }
}

/// Accept an SSP confirmation request.
pub fn ssp_confirm_reply(addr: &BdAddr, accept: bool) {
    let mut a = *addr;
    // SAFETY: `a` is valid for the call and the stack copies it.
    let _ = unsafe { sys::esp_bt_gap_ssp_confirm_reply(a.as_mut_ptr(), accept) };
}

/// Answer a legacy PIN request with `pin` (at most 16 digits).
pub fn pin_reply(addr: &BdAddr, accept: bool, pin: &[u8]) {
    let mut a = *addr;
    let mut code = [0u8; 16];
    let len = pin.len().min(code.len());
    if let (Some(dst), Some(src)) = (code.get_mut(..len), pin.get(..len)) {
        dst.copy_from_slice(src);
    }
    // SAFETY: both buffers are valid for the call and the stack copies them.
    let _ =
        unsafe { sys::esp_bt_gap_pin_reply(a.as_mut_ptr(), accept, len as u8, code.as_mut_ptr()) };
}

// ---- HID device ----

/// `esp_bt_hid_device_register_callback(hidd_cb)`.
pub fn hid_register_callback() -> esp_err_t {
    // SAFETY: `hidd_cb` is a valid callback for the life of the program.
    unsafe { sys::esp_bt_hid_device_register_callback(Some(hidd_cb)) }
}

/// `esp_bt_hid_device_init`: continues in `hidd_cb` (INIT, then REGISTER_APP).
pub fn hid_init() -> esp_err_t {
    // SAFETY: no arguments.
    unsafe { sys::esp_bt_hid_device_init() }
}

/// Register the HID app: the name, description and provider (50-byte zero-padded SDP strings, F31), the
/// gamepad subclass, the descriptor, and an all-zero QoS (as BlueCubeMod). The stack reads these through
/// pointers later, in its own task (`btc_hd_register_app`), so they live in statics, as in the C firmware.
pub fn hid_register_app(
    name: &'static [u8; 50],
    description: &'static [u8; 50],
    provider: &'static [u8; 50],
    descriptor: &'static [u8],
) -> esp_err_t {
    static mut APP: Option<sys::esp_hidd_app_param_t> = None;
    static mut QOS: sys::esp_hidd_qos_param_t = sys::esp_hidd_qos_param_t {
        service_type: 0,
        token_rate: 0,
        token_bucket_size: 0,
        peak_bandwidth: 0,
        access_latency: 0,
        delay_variation: 0,
    };
    // SAFETY: called once, from the BTC task (hidd_cb INIT), the only user of these two statics; the stack only
    // reads them, until it has handled the registration. `descriptor` is read, never written.
    unsafe {
        let app = addr_of_mut!(APP);
        *app = Some(sys::esp_hidd_app_param_t {
            name: name.as_ptr().cast::<c_char>(),
            description: description.as_ptr().cast::<c_char>(),
            provider: provider.as_ptr().cast::<c_char>(),
            subclass: sys::ESP_HID_CLASS_GPD as u8,
            desc_list: descriptor.as_ptr().cast_mut(),
            desc_list_len: descriptor.len() as core::ffi::c_int,
        });
        match (*app).as_mut() {
            Some(param) => {
                sys::esp_bt_hid_device_register_app(param, addr_of_mut!(QOS), addr_of_mut!(QOS))
            }
            None => sys::ESP_FAIL,
        }
    }
}

/// `esp_bt_hid_device_send_report(INTRDATA, id, 48, body)`. The stack copies the data.
pub fn hid_send_report(id: u8, body: &[u8; 48]) -> esp_err_t {
    let mut tmp = *body;
    // SAFETY: `tmp` is valid for 48 bytes; the stack copies it (`btc_hd_arg_deep_copy`).
    unsafe {
        sys::esp_bt_hid_device_send_report(
            sys::esp_hidd_report_type_t_ESP_HIDD_REPORT_TYPE_INTRDATA,
            id,
            48,
            tmp.as_mut_ptr(),
        )
    }
}

/// Answer a GET_REPORT / SET_REPORT: success, or "invalid report id".
pub fn hid_report_error(success: bool) -> esp_err_t {
    let rsp = if success {
        sys::esp_hidd_handshake_error_t_ESP_HID_PAR_HANDSHAKE_RSP_SUCCESS
    } else {
        sys::esp_hidd_handshake_error_t_ESP_HID_PAR_HANDSHAKE_RSP_ERR_INVALID_REP_ID
    };
    // SAFETY: plain integer.
    unsafe { sys::esp_bt_hid_device_report_error(rsp) }
}

/// `esp_bt_hid_device_connect(host)`.
pub fn hid_connect(host: &BdAddr) -> esp_err_t {
    let mut a = *host;
    // SAFETY: `a` is valid for the call and the stack copies it.
    unsafe { sys::esp_bt_hid_device_connect(a.as_mut_ptr()) }
}

/// `esp_bt_hid_device_disconnect`.
pub fn hid_disconnect() -> esp_err_t {
    // SAFETY: no arguments.
    unsafe { sys::esp_bt_hid_device_disconnect() }
}

/// `esp_bt_hid_device_virtual_cable_unplug`.
pub fn hid_virtual_cable_unplug() -> esp_err_t {
    // SAFETY: no arguments.
    unsafe { sys::esp_bt_hid_device_virtual_cable_unplug() }
}

// ---- SDP ----

/// `esp_sdp_register_callback(sdp_cb)`, then `esp_sdp_init` (F49); the results are not used, as in C.
pub fn sdp_register_and_init() {
    // SAFETY: `sdp_cb` is a valid callback for the life of the program.
    let _ = unsafe { sys::esp_sdp_register_callback(Some(sdp_cb)) };
    // SAFETY: no arguments.
    let _ = unsafe { sys::esp_sdp_init() };
}

/// Create the primary Device Identification record (USB vendor id source).
pub fn sdp_create_dip_record(
    vendor: u16,
    product: u16,
    version: u16,
    profile_version: i32,
) -> esp_err_t {
    // SAFETY: a C union of plain numbers, a bool and arrays: all-zero is a valid value. The whole union is
    // zeroed (`memset(&rec, 0, sizeof(rec))` in the C firmware), not only its `dip` member, so the bytes
    // past `dip` are zero too.
    let mut record: sys::esp_bluetooth_sdp_record_t = unsafe { core::mem::zeroed() };
    // The header's two "unused" numbers are -1 (as the C firmware).
    // SAFETY: `dip` is the member written; the stack copies the record.
    unsafe {
        record.dip.hdr.type_ = sys::esp_bluetooth_sdp_types_t_ESP_SDP_TYPE_DIP_SERVER;
        record.dip.hdr.rfcomm_channel_number = -1;
        record.dip.hdr.l2cap_psm = -1;
        record.dip.hdr.profile_version = profile_version;
        record.dip.vendor = vendor;
        record.dip.vendor_id_source =
            sys::esp_sdp_vendor_id_source_t_ESP_SDP_VENDOR_ID_SRC_USB as u16;
        record.dip.product = product;
        record.dip.version = version;
        record.dip.primary_record = true;
        sys::esp_sdp_create_record(&mut record)
    }
}

// ---- the callbacks ----

fn conn_state(s: sys::esp_hidd_connection_state_t) -> ConnState {
    match s {
        sys::esp_hidd_connection_state_t_ESP_HIDD_CONN_STATE_CONNECTED => ConnState::Connected,
        sys::esp_hidd_connection_state_t_ESP_HIDD_CONN_STATE_CONNECTING => ConnState::Connecting,
        sys::esp_hidd_connection_state_t_ESP_HIDD_CONN_STATE_DISCONNECTED => {
            ConnState::Disconnected
        }
        sys::esp_hidd_connection_state_t_ESP_HIDD_CONN_STATE_DISCONNECTING => {
            ConnState::Disconnecting
        }
        _ => ConnState::Unknown,
    }
}

/// Copy interrupt-channel data out of the stack's buffer into `buf`. Longer than [`INTR_MAX`]: cut and counted.
///
/// # Safety
///
/// `src` is null or valid for `len` bytes for the duration of the call.
unsafe fn copy_data(buf: &mut [u8; INTR_MAX], src: *const u8, len: u16) -> &[u8] {
    let len = usize::from(len);
    if src.is_null() || len == 0 {
        return &[];
    }
    let n = len.min(INTR_MAX);
    if len > n {
        INTR_TRUNCATED.fetch_add(1, Ordering::Relaxed);
    }
    // SAFETY: by the contract of this function.
    let from = unsafe { core::slice::from_raw_parts(src, n) };
    match buf.get_mut(..n) {
        Some(dst) => {
            dst.copy_from_slice(from);
            dst
        }
        None => &[],
    }
}

/// `esp_hidd_cb_t`: runs in the Bluedroid BTC task (core 0).
unsafe extern "C" fn hidd_cb(
    event: sys::esp_hidd_cb_event_t,
    param: *mut sys::esp_hidd_cb_param_t,
) {
    // SAFETY: Bluedroid passes a pointer that is valid for the call (or null, handled).
    let Some(p) = (unsafe { param.as_ref() }) else {
        return;
    };
    let mut buf = [0u8; INTR_MAX];
    // SAFETY: the event code says which member of the union the stack filled.
    let ev = unsafe {
        match event {
            sys::esp_hidd_cb_event_t_ESP_HIDD_INIT_EVT => HidEvent::Init {
                status: p.init.status as i32,
            },
            sys::esp_hidd_cb_event_t_ESP_HIDD_REGISTER_APP_EVT => HidEvent::RegisterApp {
                status: p.register_app.status as i32,
            },
            sys::esp_hidd_cb_event_t_ESP_HIDD_OPEN_EVT => HidEvent::Open {
                status: p.open.status as i32,
                conn: conn_state(p.open.conn_status),
                addr: p.open.bd_addr,
            },
            sys::esp_hidd_cb_event_t_ESP_HIDD_CLOSE_EVT => HidEvent::Close {
                conn: conn_state(p.close.conn_status),
            },
            sys::esp_hidd_cb_event_t_ESP_HIDD_SEND_REPORT_EVT => HidEvent::SendReport {
                status: p.send_report.status as i32,
                reason: p.send_report.reason,
                report_type: p.send_report.report_type as u8,
                report_id: p.send_report.report_id,
            },
            sys::esp_hidd_cb_event_t_ESP_HIDD_INTR_DATA_EVT => {
                let d = p.intr_data;
                HidEvent::IntrData {
                    report_id: d.report_id,
                    data: copy_data(&mut buf, d.data, d.len),
                }
            }
            sys::esp_hidd_cb_event_t_ESP_HIDD_SET_REPORT_EVT => {
                let d = p.set_report;
                HidEvent::SetReport {
                    report_type: d.report_type as u8,
                    report_id: d.report_id,
                    data: copy_data(&mut buf, d.data, d.len),
                }
            }
            sys::esp_hidd_cb_event_t_ESP_HIDD_GET_REPORT_EVT => HidEvent::GetReport {
                report_type: p.get_report.report_type as u8,
                report_id: p.get_report.report_id,
            },
            sys::esp_hidd_cb_event_t_ESP_HIDD_VC_UNPLUG_EVT => HidEvent::VcUnplug {
                status: p.vc_unplug.status as i32,
            },
            _ => return,
        }
    };
    super::hidd::on_event(ev);
}

/// `esp_bt_gap_cb_t`: runs in the Bluedroid BTC task.
unsafe extern "C" fn gap_cb(
    event: sys::esp_bt_gap_cb_event_t,
    param: *mut sys::esp_bt_gap_cb_param_t,
) {
    // SAFETY: Bluedroid passes a pointer that is valid for the call (or null, handled).
    let Some(p) = (unsafe { param.as_ref() }) else {
        return;
    };
    // SAFETY: the event code says which member of the union the stack filled.
    let ev = unsafe {
        match event {
            sys::esp_bt_gap_cb_event_t_ESP_BT_GAP_AUTH_CMPL_EVT => {
                GapRaw::Bridge(GapEvent::AuthComplete {
                    status: p.auth_cmpl.stat as i32,
                    addr: p.auth_cmpl.bda,
                })
            }
            sys::esp_bt_gap_cb_event_t_ESP_BT_GAP_CFM_REQ_EVT => GapRaw::Confirm(p.cfm_req.bda),
            sys::esp_bt_gap_cb_event_t_ESP_BT_GAP_PIN_REQ_EVT => GapRaw::PinRequest(p.pin_req.bda),
            sys::esp_bt_gap_cb_event_t_ESP_BT_GAP_MODE_CHG_EVT => {
                GapRaw::Bridge(GapEvent::ModeChange {
                    sniff: u32::from(p.mode_chg.mode) == sys::ESP_BT_PM_MD_SNIFF,
                    interval: p.mode_chg.interval,
                })
            }
            sys::esp_bt_gap_cb_event_t_ESP_BT_GAP_ACL_CONN_CMPL_STAT_EVT => {
                GapRaw::Bridge(GapEvent::AclConnected {
                    ok: p.acl_conn_cmpl_stat.stat == sys::esp_bt_status_t_ESP_BT_STATUS_SUCCESS,
                    addr: p.acl_conn_cmpl_stat.bda,
                })
            }
            sys::esp_bt_gap_cb_event_t_ESP_BT_GAP_ACL_DISCONN_CMPL_STAT_EVT => {
                // The whole value, as the C firmware prints it: Bluedroid reports `0x100 | HCI reason`.
                GapRaw::Bridge(GapEvent::AclDisconnected {
                    reason: p.acl_disconn_cmpl_stat.reason,
                })
            }
            _ => return,
        }
    };
    super::gap::on_event(ev);
}

/// `esp_sdp_cb_t`: runs in the Bluedroid BTC task.
unsafe extern "C" fn sdp_cb(event: sys::esp_sdp_cb_event_t, param: *mut sys::esp_sdp_cb_param_t) {
    // SAFETY: Bluedroid passes a pointer that is valid for the call (or null, handled).
    let Some(p) = (unsafe { param.as_ref() }) else {
        return;
    };
    // SAFETY: the event code says which member of the union the stack filled.
    let ev = unsafe {
        match event {
            sys::esp_sdp_cb_event_t_ESP_SDP_INIT_EVT => SdpEvent::Init {
                status: p.init.status as i32,
            },
            sys::esp_sdp_cb_event_t_ESP_SDP_CREATE_RECORD_COMP_EVT => SdpEvent::RecordCreated {
                status: p.create_record.status as i32,
            },
            _ => return,
        }
    };
    super::sdp::on_event(ev);
}

/// The raw report type numbers the core compares (`hal::report_type`), checked against the stack's.
const _: () = {
    assert!(report_type::INPUT as u32 == sys::esp_hidd_report_type_t_ESP_HIDD_REPORT_TYPE_INPUT);
    assert!(report_type::OUTPUT as u32 == sys::esp_hidd_report_type_t_ESP_HIDD_REPORT_TYPE_OUTPUT);
};

/// The `esp_hidd_status_t` numbers the core compares (`hal::hidd_status`), checked against the stack's.
const _: () = {
    assert!(hidd_status::SUCCESS as u32 == sys::esp_hidd_status_t_ESP_HIDD_SUCCESS);
    assert!(hidd_status::ERROR as u32 == sys::esp_hidd_status_t_ESP_HIDD_ERROR);
    assert!(hidd_status::NO_RES as u32 == sys::esp_hidd_status_t_ESP_HIDD_NO_RES);
    assert!(hidd_status::BUSY as u32 == sys::esp_hidd_status_t_ESP_HIDD_BUSY);
};
