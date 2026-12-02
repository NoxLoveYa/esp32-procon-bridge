/*
 * procon_bt_shim: the Bluedroid internals the Rust firmware needs and ESP-IDF does not export.
 *
 * This is the C firmware's bt_btc.h with a `shim_` prefix (docs/V2-DESIGN.md 3.3, D3), plus the debug-log
 * hook (D4). The functions are compiled with the bt component's private include directories (see
 * CMakeLists.txt), so the field offsets of tACL_CONN, tBTM_PM_MCB, tHID_CONN, tL2C_LCB, btm_cb, l2cb and
 * hd_cb always match the IDF this firmware is built with.
 *
 * Rules for this header and its implementation:
 *  - Plain C types only (no Bluedroid types): bindgen output stays stable, and Rust never sees a private
 *    struct.
 *  - No project logic. Each function is one stack operation. Timing, retries and decisions live in Rust.
 *  - The declarations are unconditional; the debug functions are only compiled when
 *    CONFIG_PROCON_DEBUG_LOG is set (components/procon_bt_shim/Kconfig, set by sdkconfig.debug).
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * Run fn(arg) later in the Bluedroid BTC task (core 0), the task that also runs hidd_cb. It posts a
 * BTC_PID_ALARM message (btc_alarm_handler calls the callback), the stack's own "run this in the BTC
 * context" hook. arg is carried by value in the message, so it must stay valid until fn runs (use a
 * constant or a static). False when the message could not be queued.
 */
bool shim_run(void (*fn)(void *), void *arg);

/*
 * Allow or forbid sniff (and hold, park) on the live link to peer, in BTA's per-peer record and in
 * the controller (HCI Write Link Policy Settings). Forbidding also wakes a link that is in sniff.
 * Must be called from the BTC task (hidd_cb or a shim_run callback).
 */
void shim_set_peer_sniff(bool allow, const uint8_t peer[6]);

/*
 * Keep Bluedroid's own power manager out of the power-mode changes of the live link to peer, while the
 * controller keeps accepting the peer's sniff requests: sniff (and park) leave BTA's per-peer link policy,
 * the policy written to the controller keeps sniff. BTA's HID device profile asks for a 10..18 slot sniff
 * after every report (bta_hd_send_report_act: bta_sys_busy, bta_sys_idle) and wakes a longer sniff of the
 * Switch to get it; bta_dm_pm_set_mode ignores the request when BTA's own record has no sniff. Does not
 * wake the link. BTC task. False when BTA has no record of the link (the caller tries again later).
 */
bool shim_pm_quiet(const uint8_t peer[6]);

/* BTM's power-mode record of the live link to peer (read only, racy by nature: diagnostics). state is
 * BTM_PM_STS_*: 0 active, 1 hold, 2 sniff, 3 park, 4 ssr, 5 pending (bit 0x80: a command is stored behind it);
 * pend_handle is the ACL handle that has a power command in flight (0xFFFF = none). False when the
 * link is unknown. */
typedef struct {
    uint16_t acl_handle;
    uint16_t pend_handle;
    uint16_t interval;
    uint8_t state;
} shim_pm_t;
bool shim_pm_state(const uint8_t peer[6], shim_pm_t *out);

/* Wake a link BTM's power-mode state machine will not wake itself (stale "command pending"): drop
 * that marker and send HCI Exit_Sniff_Mode. BTC task. False when the link or the command is not
 * available. */
bool shim_force_active(const uint8_t peer[6]);

/* Clear the HID device layer's stale "channel congested" flag: the root cause of the "connected but
 * every send refused" state after a reconnection. Returns whether it was set. Safe while connected: a
 * really congested channel sets it again on the next send. BTC task. */
bool shim_hid_clear_congested(void);

/* The HID device layer's connection record (diagnostics): conn_flags (0x01 originator, 0x02 / 0x04 /
 * 0x08 / 0x10 control and interrupt channel configuration done by him / by me, 0x20 congested),
 * conn_state (HID_CONN_STATE_*: 0 unused ... 4 connected as far as the layer knows), the device state
 * (HIDD_DEV_*) and the L2CAP channel ids. Racy by nature. */
typedef struct {
    uint16_t ctrl_cid;
    uint16_t intr_cid;
    uint8_t conn_flags;
    uint8_t conn_state;
    uint8_t dev_state;
} shim_hid_t;
void shim_hid_state(shim_hid_t *out);

/* L2CAP's view of the controller's ACL buffers and of the link (diagnostics): window = buffers the host
 * may still hand to the controller (0 while all are in flight), buffers = the controller's total,
 * sent_not_acked / quota = packets of this link in flight / allowed, partial = a segmented packet is
 * being sent, link_state = LST_*. Racy by nature. */
typedef struct {
    uint16_t window;
    uint16_t buffers;
    uint16_t sent_not_acked;
    uint16_t quota;
    uint8_t partial;
    uint8_t link_state;
} shim_l2c_t;
bool shim_l2c_state(const uint8_t peer[6], shim_l2c_t *out);

/* When the HID device layer has no connection (state "unused"), reset its per-connection flags, which
 * the stack only resets for incoming connections, so that our next outgoing connection starts clean.
 * Returns whether it did. BTC task. */
bool shim_hid_reset_flags_if_idle(void);

/* Repair a power manager stuck in "pending" (L2CAP then sends nothing on the link). Returns whether
 * BTM's power-mode state was stale. BTC task. */
bool shim_pm_repair(const uint8_t peer[6]);

/* Debug build only (CONFIG_PROCON_DEBUG_LOG): set the HID layer's stale congested flag by hand. BTC task. */
void shim_debug_set_congested(void);
/* Debug build only: fake the stuck power-manager state (see shim_pm_repair). BTC task. */
void shim_debug_pm_pending(const uint8_t peer[6]);

/* HCI Disconnect of the ACL link to peer, for when the link is too stuck for L2CAP to close it. The
 * stack reports the close afterwards as for any disconnect. Any task that may call HCI. */
bool shim_acl_disconnect(const uint8_t peer[6]);

/* Default link policy for new ACL links (BTM_SetDefaultLinkPolicy). Call from the BTC task. */
void shim_set_default_policy(uint16_t policy);

/*
 * Tell BTM the live ACL link to peer is mutually authenticated (BTM_ACL_LEGACY_AUTH_SELF). Without it,
 * IDF 5.5's BIAS countermeasure re-authenticates the link before it accepts the Switch's HID control
 * channel (PSM 0x11), and the Switch drops the link (see bt_shim.c). Any task; the link must exist
 * (no-op if not).
 */
void shim_mark_peer_authenticated(const uint8_t peer[6]);

/* Wrap BTM's authentication-complete callback so a successful (SSP) authentication marks the link as
 * above in the same Bluedroid task, right after the stack reset the flag. Call once, after
 * esp_bluedroid_enable(). False when BTM has no callback to wrap yet. */
bool shim_install_auth_complete_hook(void);

/* What the stack's BTM layer believes the scan state is (not read back from the controller). */
typedef struct {
    uint16_t disc_mode;     /* BTM_NON_DISCOVERABLE 0, BTM_LIMITED_DISCOVERABLE 1, BTM_GENERAL_DISCOVERABLE 2 */
    uint16_t inq_window;    /* inquiry scan window, 0.625 ms slots */
    uint16_t inq_interval;  /* inquiry scan interval, 0.625 ms slots */
    uint16_t conn_mode;     /* BTM_NON_CONNECTABLE 0, BTM_CONNECTABLE 1 */
    uint16_t page_window;
    uint16_t page_interval;
    uint32_t cod;           /* class of device as the BTM layer holds it */
} shim_visibility_t;

/* Completion of a raw HCI command: opcode (0 for an error status event), status, return parameters.
 * Runs in a Bluedroid task: keep it short. */
typedef void (*shim_hci_cb_t)(uint16_t opcode, uint8_t status, const uint8_t *params, uint8_t len);

/* Send a raw HCI command (opcode as in the spec, e.g. 0x0C19 Read Scan Enable) and report the
 * controller's answer to cb (NULL: ignore the answer). Any task. */
bool shim_hci_command(uint16_t opcode, const uint8_t *params, uint8_t len, shim_hci_cb_t cb);

/* Fill *v from BTM_ReadDiscoverability / BTM_ReadConnectability / BTM_ReadDeviceClass. Any task. */
void shim_read_visibility(shim_visibility_t *v);

/* The chip revision as INFO reports it: major * 100 + minor, from esp_chip_info (v3.1 = 301). */
uint16_t shim_chip_revision(void);

/* esp_bt_controller_init() with BT_CONTROLLER_INIT_CONFIG_DEFAULT(): a function-like C macro that fills a
 * config struct from this build's sdkconfig, so bindgen cannot see it and Rust cannot copy it without
 * guessing the fields. Returns the esp_err_t. */
int32_t shim_bt_controller_init_default(void);

/*
 * Debug-log hook (debug_hook.c, CONFIG_PROCON_DEBUG_LOG only; the functions exist in every build and
 * do nothing without it).
 *
 * shim_debug_log_start creates a FreeRTOS no-split ring buffer of `bytes` bytes and installs the
 * esp_log vprintf hook that writes each formatted line (at most SHIM_DEBUG_LINE_MAX bytes, no trailing
 * newline) into it with a zero timeout, never waiting. Rust drains the ring with shim_debug_log_receive
 * (xRingbufferReceive; esp-idf-sys's bindings do not include freertos/ringbuf.h, so the two ring calls
 * are wrapped here) and reports shim_debug_log_dropped() lines that did not fit. Returns false when the
 * ring could not be created or the build has no debug log.
 */
#define SHIM_DEBUG_LINE_MAX 200
bool shim_debug_log_start(size_t bytes);
/* Wait up to timeout_ms for the next line. NULL when none came (or no ring). Otherwise *len is the line
 * length (no terminator) and the pointer must go back with shim_debug_log_return. One consumer only. */
const char *shim_debug_log_receive(size_t *len, uint32_t timeout_ms);
void shim_debug_log_return(const char *item);
/* Lines dropped because the ring was full, since start (wraps). */
uint32_t shim_debug_log_dropped(void);

#ifdef __cplusplus
}
#endif
