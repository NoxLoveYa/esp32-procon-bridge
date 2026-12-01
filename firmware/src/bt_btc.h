/*
 * Bluedroid internals this firmware needs and ESP-IDF does not export (compiled with the bt
 * component's private include paths, see CMakeLists.txt). Everything here is a thin wrapper over a
 * plain C function of the stack, so the real prototypes and constants are used.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

/*
 * Run fn(arg) later in the Bluedroid BTC task (core 0), the task that also runs hidd_cb. It posts a
 * BTC_PID_ALARM message (btc_alarm_handler calls the callback), the stack's own "run this in the BTC
 * context" hook. arg is carried by value in the message, so it must stay valid until fn runs (use a
 * static or a constant). False when the message could not be queued.
 */
bool bt_btc_run(void (*fn)(void *), void *arg);

/*
 * Allow or forbid sniff (and hold, park) on the live link to peer, in BTA's per-peer record and in
 * the controller (HCI Write Link Policy Settings). Forbidding also wakes a link that is in sniff.
 * Must be called from the BTC task (hidd_cb or a bt_btc_run callback).
 */
void bt_btc_set_peer_sniff(bool allow, const uint8_t peer[6]);

/* BTM's power-mode record of the live link to peer (read only, racy by nature: diagnostics). state is
 * BTM_PM_STS_*: 0 active, 1 hold, 2 sniff, 3 park, 4 ssr, 5 pending (bit 0x80: a command is stored behind it);
 * pend_handle is the ACL handle that has a power command in flight (0xFFFF = none). False when the
 * link is unknown. */
typedef struct {
    uint16_t acl_handle;
    uint16_t pend_handle;
    uint16_t interval;
    uint8_t state;
} bt_btc_pm_t;
bool bt_btc_pm_state(const uint8_t peer[6], bt_btc_pm_t *out);

/* Wake a link BTM's power-mode state machine will not wake itself (stale "command pending"): drop
 * that marker and send HCI Exit_Sniff_Mode. BTC task. False when the link or the command is not
 * available. */
bool bt_btc_force_active(const uint8_t peer[6]);

/* Clear the HID device layer's stale "channel congested" flag (see bt_btc.c): the root cause of the
 * "connected but every send refused" state after a reconnection. Returns whether it was set. Safe
 * while connected: a really congested channel sets it again on the next send. BTC task. */
bool bt_btc_hid_clear_congested(void);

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
} bt_btc_hid_t;
void bt_btc_hid_state(bt_btc_hid_t *out);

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
} bt_btc_l2c_t;
bool bt_btc_l2c_state(const uint8_t peer[6], bt_btc_l2c_t *out);

/* When the HID device layer has no connection (state "unused"), reset its per-connection flags, which
 * the stack only resets for incoming connections, so that our next outgoing connection starts clean.
 * Returns whether it did. BTC task. */
bool bt_btc_hid_reset_flags_if_idle(void);

/* Repair a power manager stuck in "pending" (L2CAP then sends nothing on the link): see bt_btc.c.
 * Returns whether BTM's power-mode state was stale. BTC task. */
bool bt_btc_pm_repair(const uint8_t peer[6]);

#if PROCON_DEBUG_LOG
/* Debug build only: set the HID layer's stale congested flag by hand. BTC task. */
void bt_btc_debug_set_congested(void);
/* Debug build only: fake the stuck power-manager state (see bt_btc_pm_repair). BTC task. */
void bt_btc_debug_pm_pending(const uint8_t peer[6]);
#endif

/* HCI Disconnect of the ACL link to peer, for when the link is too stuck for L2CAP to close it. The
 * stack reports the close afterwards as for any disconnect. Any task that may call HCI. */
bool bt_btc_acl_disconnect(const uint8_t peer[6]);

/* Default link policy for new ACL links (BTM_SetDefaultLinkPolicy). Call from the BTC task. */
void bt_btc_set_default_policy(uint16_t policy);

/*
 * Tell BTM the live ACL link to peer is mutually authenticated (BTM_ACL_LEGACY_AUTH_SELF). Without it,
 * IDF 5.5's BIAS countermeasure re-authenticates the link before it accepts the Switch's HID control
 * channel (PSM 0x11), about 30 ms during which the interrupt channel request (PSM 0x13) arrives and
 * is rejected, and the Switch drops the link (see bt_btc.c). Any task; the link must exist (no-op if not).
 */
void bt_btc_mark_peer_authenticated(const uint8_t peer[6]);

/* Wrap BTM's authentication-complete callback so a successful (SSP) authentication marks the link as
 * above in the same Bluedroid task, right after the stack reset the flag. Call once, after
 * esp_bluedroid_enable(). False when BTM has no callback to wrap yet. */
bool bt_btc_install_auth_complete_hook(void);

/* What the stack's BTM layer believes the scan state is (not read back from the controller). */
typedef struct {
    uint16_t disc_mode;     /* BTM_NON_DISCOVERABLE 0, BTM_LIMITED_DISCOVERABLE 1, BTM_GENERAL_DISCOVERABLE 2 */
    uint16_t inq_window;    /* inquiry scan window, 0.625 ms slots */
    uint16_t inq_interval;  /* inquiry scan interval, 0.625 ms slots */
    uint16_t conn_mode;     /* BTM_NON_CONNECTABLE 0, BTM_CONNECTABLE 1 */
    uint16_t page_window;
    uint16_t page_interval;
    uint32_t cod;           /* class of device as the BTM layer holds it */
} bt_btc_visibility_t;

/* Completion of a raw HCI command: opcode (0 for an error status event), status, return parameters.
 * Runs in a Bluedroid task: keep it short. */
typedef void (*bt_btc_hci_cb_t)(uint16_t opcode, uint8_t status, const uint8_t *params, uint8_t len);

/* Send a raw HCI command (opcode as in the spec, e.g. 0x0C19 Read Scan Enable) and report the
 * controller's answer to cb (NULL: ignore the answer). Any task. */
bool bt_btc_hci_command(uint16_t opcode, const uint8_t *params, uint8_t len, bt_btc_hci_cb_t cb);

/* Fill *v from BTM_ReadDiscoverability / BTM_ReadConnectability / BTM_ReadDeviceClass. Any task. */
void bt_btc_read_visibility(bt_btc_visibility_t *v);
