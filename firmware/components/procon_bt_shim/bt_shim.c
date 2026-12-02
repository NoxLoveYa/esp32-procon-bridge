/*
 * Glue to Bluedroid internals (see include/procon_bt_shim.h). Ported from the C firmware's
 * bt_btc.c (`git show d7ca66d:firmware/src/bt_btc.c`) with a `shim_` prefix; the logic is unchanged. This file is built with the
 * bt component's private include directories (components/procon_bt_shim/CMakeLists.txt); no other
 * file of the firmware includes stack headers.
 *
 * Verified against framework-espidf 3.50503.0 (ESP-IDF 5.5.3):
 *  - bta_sys_set_policy / bta_sys_clear_policy: host/bluedroid/bta/sys/bta_sys_conn.c:396 / :413,
 *    prototypes in bta/bta_sys.h:283-284: (UINT8 id, UINT8 policy, BD_ADDR peer_addr). They call
 *    bta_dm_policy_cback (bta_dm_act.c), which edits the BTA per-peer link_policy that
 *    bta_dm_pm_set_mode checks (bta_dm_pm.c:635) and writes it to the controller with
 *    BTM_SetLinkPolicy; clearing sniff/park also wakes the link (bta_dm_pm_active).
 *  - BTA_ID_HD = 20 (bta/bta_sys.h:80), the id the HID device profile uses for its power requests.
 *  - btc_transfer_context + BTC_PID_ALARM / btc_alarm_handler: common/btc/core/btc_task.c,
 *    btc_alarm.c: the alarm handler calls arg->cb(arg->cb_data) in the BTC task.
 *  - Raw HCI commands (shim_hci_command): hci_get_cmd_buf and hci_cmd_metadata_t (stack/hcimsgs.h),
 *    hci_layer_get_interface()->transmit_command (hci/hci_layer.h, hci_layer.c:262, which queues the
 *    command and reads the callbacks from the metadata). BTM_Read* (stack/btm_api.h) for the scan state.
 */
#include "sdkconfig.h" /* CONFIG_PROCON_DEBUG_LOG is tested below */
#include "procon_bt_shim.h"

#include <string.h>

#include "esp_bt_main.h" /* esp_bluedroid_get_status */
#include "bta/bta_sys.h"
#include "bta/bta_api.h" /* the types bta_dm_int.h expects to be declared before it */
#include "bta_dm_int.h" /* bta/dm/include: bta_dm_find_peer_device, tBTA_DM_PEER_DEVICE */
#include "btc/btc_task.h"
#include "btc/btc_alarm.h" /* needs btc_msg_t from btc_task.h */
#include "hci/hci_layer.h"
#include "osi/allocator.h"
#include "btm_int.h" /* stack/btm/include: btm_bda_to_acl, btm_sec_update_legacy_auth_state, btm_cb */
#include "l2c_int.h" /* stack/l2cap/include: l2cu_find_lcb_by_bd_addr, l2c_link_check_send_pkts */
#include "hid_int.h" /* stack/hid/include: hd_cb, HID_CONN_FLAGS_*, HID_CONN_STATE_* */
#include "stack/btm_api.h"
#include "stack/hcidefs.h"
#include "stack/hcimsgs.h"

/* HCI_ENABLE_* (stack/hcidefs.h): hold 0x0002, sniff 0x0004, park 0x0008. */
#define SNIFF_POLICY_BITS (HCI_ENABLE_SNIFF_MODE | HCI_ENABLE_PARK_MODE | HCI_ENABLE_HOLD_MODE)

/* btm_pm.c keeps this one private: set in tBTM_PM_MCB.state while a command is stored behind a pending one. */
#define PM_STORED_MASK 0x80

extern void BTM_SetDefaultLinkPolicy(UINT16 settings);

bool shim_run(void (*fn)(void *), void *arg)
{
    /* Before esp_bluedroid_enable() (or after a failed start) there is no BTC thread: btc_transfer_context
     * would assert in osi_thread_post(NULL) (osi/thread.c) and abort the firmware. Refuse instead. */
    if (esp_bluedroid_get_status() != ESP_BLUEDROID_STATUS_ENABLED) {
        return false;
    }
    btc_msg_t msg = {
        .sig = BTC_SIG_API_CALL,
        .pid = BTC_PID_ALARM,
        .act = 0,
    };
    btc_alarm_args_t args = {
        .cb = fn,
        .cb_data = arg,
    };
    return btc_transfer_context(&msg, &args, sizeof(args), NULL, NULL) == BT_STATUS_SUCCESS;
}

void shim_set_peer_sniff(bool allow, const uint8_t peer[6])
{
    BD_ADDR addr;
    memcpy(addr, peer, sizeof(addr));
    if (allow) {
        bta_sys_set_policy(BTA_ID_HD, SNIFF_POLICY_BITS, addr);
    } else {
        bta_sys_clear_policy(BTA_ID_HD, SNIFF_POLICY_BITS, addr);
    }
}

/* BTA's HID device profile calls bta_sys_busy + bta_sys_idle for every report sent (bta_hd_act.c, bta_hd_send_report_act).
 * The HD row of bta_dm_pm_spec (bta_dm_cfg.c, const, in flash) answers busy with BTA_DM_PM_SNIFF5 (10..18 slots,
 * no delay) and idle with SNIFF4 after 5 s. bta_dm_pm_set_mode (bta_dm_pm.c:629) runs it unless the peer's BTA
 * record has no sniff bit ("Link policy disallows SNIFF, ignore request"). BTM_SetPowerMode then wakes a link
 * whose sniff interval is above the 18 slot maximum (the 24 slots the Switch asks for with Bluetooth audio:
 * BTM_SetPowerMode / btm_pm_snd_md_req, "needs to wake, then sleep") and sniffs it again, while the Switch
 * negotiates its own interval: mode changes crossing on the air, with ACL data queued. Measured: every stuck
 * link of the traces of 2026-12-02 (BTM mode SNIFF / PENDING 0x85, controller window 0 of 9) came 1 to 2 s after
 * a 24 slot sniff and two more sniff entries; with the policy cleared (key 0x04 = 0) none did.
 *
 * So the BTA record loses sniff, and the controller (BTM_SetLinkPolicy, HCI Write Link Policy Settings) keeps
 * it: the Switch's own sniff requests are accepted, ours are never made. Nothing else rewrites the BTA record
 * of a HID link (bta_dm_policy_cback: only the role-switch bit for A2DP links). BTC task. */
bool shim_pm_quiet(const uint8_t peer[6])
{
    BD_ADDR addr;
    memcpy(addr, peer, sizeof(addr));
    tBTA_DM_PEER_DEVICE *dev = bta_dm_find_peer_device(addr);
    if (!dev) {
        return false;
    }
    UINT16 policy = dev->link_policy | SNIFF_POLICY_BITS;
    dev->link_policy &= (UINT16)~(HCI_ENABLE_SNIFF_MODE | HCI_ENABLE_PARK_MODE);
    BTM_SetLinkPolicy(addr, &policy);
    return true;
}

bool shim_pm_state(const uint8_t peer[6], shim_pm_t *out)
{
    BD_ADDR addr;
    memcpy(addr, peer, sizeof(addr));
    tACL_CONN *acl = btm_bda_to_acl(addr, BT_TRANSPORT_BR_EDR);
    out->pend_handle = btm_cb.pm_pend_link_hdl;
    if (!acl || !acl->p_pm_mode_db) {
        return false;
    }
    out->acl_handle = acl->hci_handle;
    out->state = acl->p_pm_mode_db->state;
    out->interval = acl->p_pm_mode_db->interval;
    return true;
}

/* BTM's power-mode state machine can stay "command pending" for ever (measured on a Switch 2 from the
 * second connection of a run on: btm_cb.pm_pend_link_hdl equals the live link's handle while the
 * link sits in sniff). Every BTM_SetPowerMode, and so bta_sys_clear_policy's wake-up, is then stored
 * behind it and never sent. Drop the stale pending marker and send HCI Exit_Sniff_Mode ourselves;
 * the controller's mode-change event then updates BTM's record as usual.
 *
 * The marker is one for all links, and btm_pm_proc_cmd_status (btm_pm.c) clears it only when it finds the
 * record of the link the command went to. A command still in flight when its link died leaves that link's
 * handle behind. Measured on every second connection of a run (ACL handles alternate 0x80 / 0x81): ACL 0x80
 * with the marker on 0x81, the link before; BTM_SetPowerMode then stores every command for every link, for
 * ever, and the log reads "power command pending on 0x81" next to "acl 0x80". So the marker goes when it is
 * ours (the case above) and also when it names a link that no longer exists. BTC task. */
bool shim_force_active(const uint8_t peer[6])
{
    BD_ADDR addr;
    memcpy(addr, peer, sizeof(addr));
    tACL_CONN *acl = btm_bda_to_acl(addr, BT_TRANSPORT_BR_EDR);
    if (!acl) {
        return false;
    }
    UINT16 pend = btm_cb.pm_pend_link_hdl;
    if (pend != BTM_INVALID_HANDLE && (pend == acl->hci_handle || btm_handle_to_acl(pend) == NULL)) {
        btm_cb.pm_pend_link_hdl = BTM_INVALID_HANDLE;
    }
    uint8_t handle[2] = {(uint8_t)(acl->hci_handle & 0xFF), (uint8_t)(acl->hci_handle >> 8)};
    return shim_hci_command(0x0804, handle, 2, NULL); /* Exit_Sniff_Mode */
}

/* The stack's power manager can also hang in "pending" (BTM_PM_STS_PENDING: a mode-change command
 * went out and the controller's mode-change event never came). L2CAP then sends nothing on the link
 * (l2c_link_check_send_pkts returns early while the mode reads PENDING), every send is refused with a
 * congested channel, and the Switch, which receives nothing, never starts its handshake. Forget the
 * stale state, tell the controller to leave sniff (the real mode is not known) and poke L2CAP to send
 * what it holds. Returns whether the state was stale. BTC task. */
bool shim_pm_repair(const uint8_t peer[6])
{
    BD_ADDR addr;
    memcpy(addr, peer, sizeof(addr));
    tACL_CONN *acl = btm_bda_to_acl(addr, BT_TRANSPORT_BR_EDR);
    if (!acl || !acl->p_pm_mode_db) {
        return false;
    }
    tBTM_PM_MCB *pm = acl->p_pm_mode_db;
    bool stale = (pm->state & ~PM_STORED_MASK) == BTM_PM_STS_PENDING || (pm->state & PM_STORED_MASK) ||
                 btm_cb.pm_pend_link_hdl != BTM_INVALID_HANDLE;
    btm_cb.pm_pend_link_hdl = BTM_INVALID_HANDLE;
    if ((pm->state & ~PM_STORED_MASK) == BTM_PM_STS_PENDING) {
        pm->state = BTM_PM_ST_ACTIVE;
    }
    pm->state &= ~PM_STORED_MASK;
    if (stale) {
        shim_force_active(peer);
    }
    tL2C_LCB *lcb = l2cu_find_lcb_by_bd_addr(addr, BT_TRANSPORT_BR_EDR);
    if (lcb) {
        l2c_link_check_send_pkts(lcb, NULL, NULL);
    }
    return stale;
}

/* The HID device layer (hidd_conn.c) keeps its per-connection state in conn_flags and never clears it
 * between connections of our own making: hidd_conn_initiate only ORs in IS_ORIG, and the disconnect
 * paths leave every bit as it was; only an incoming control connection resets it to 0
 * (hidd_l2cif_connect_ind). A link that dies while L2CAP reports "congested" (the Switch 2 does that:
 * it stops acking, then terminates the link) leaves HID_CONN_FLAGS_CONGESTED set, and every send of the
 * next connection then fails at once with HID_ERR_CONGESTED (8): STATS shows 0 reports and about 15
 * refusals a second, the Switch gets nothing and never starts its handshake. Only a restart helped. */
bool shim_hid_clear_congested(void)
{
    tHID_CONN *c = &hd_cb.device.conn;
    bool was = (c->conn_flags & HID_CONN_FLAGS_CONGESTED) != 0;
    c->conn_flags &= (uint8_t)~HID_CONN_FLAGS_CONGESTED;
    return was;
}

void shim_hid_state(shim_hid_t *out)
{
    const tHID_CONN *c = &hd_cb.device.conn;
    out->conn_flags = c->conn_flags;
    out->conn_state = (uint8_t)c->conn_state;
    out->dev_state = (uint8_t)hd_cb.device.state;
    out->ctrl_cid = c->ctrl_cid;
    out->intr_cid = c->intr_cid;
}

bool shim_l2c_state(const uint8_t peer[6], shim_l2c_t *out)
{
    BD_ADDR addr;
    memcpy(addr, peer, sizeof(addr));
    out->window = l2cb.controller_xmit_window;
    out->buffers = l2cb.num_lm_acl_bufs;
    tL2C_LCB *lcb = l2cu_find_lcb_by_bd_addr(addr, BT_TRANSPORT_BR_EDR);
    if (!lcb) {
        return false;
    }
    out->sent_not_acked = lcb->sent_not_acked;
    out->quota = lcb->link_xmit_quota;
    out->partial = lcb->partial_segment_being_sent;
    out->link_state = (uint8_t)lcb->link_state;
    return true;
}

bool shim_hid_reset_flags_if_idle(void)
{
    tHID_CONN *c = &hd_cb.device.conn;
    if (c->conn_state != HID_CONN_STATE_UNUSED) {
        return false;
    }
    c->conn_flags = 0;
    return true;
}

#if CONFIG_PROCON_DEBUG_LOG
/* Debug build only: set the stale flag by hand (what a link that dies while congested leaves). */
void shim_debug_set_congested(void)
{
    hd_cb.device.conn.conn_flags |= HID_CONN_FLAGS_CONGESTED;
}

/* Debug build only: put BTM's power-mode record of the link into "pending" with no command in flight,
 * the state a lost mode-change event leaves behind. BTC task. */
void shim_debug_pm_pending(const uint8_t peer[6])
{
    BD_ADDR addr;
    memcpy(addr, peer, sizeof(addr));
    tACL_CONN *acl = btm_bda_to_acl(addr, BT_TRANSPORT_BR_EDR);
    if (acl && acl->p_pm_mode_db) {
        acl->p_pm_mode_db->state = BTM_PM_STS_PENDING;
        btm_cb.pm_pend_link_hdl = acl->hci_handle; /* so BTA's requests queue behind it, not replace it */
    }
}
#endif

/* HCI Disconnect (reason 0x13, remote user terminated) of the ACL link: the way out when L2CAP cannot
 * even send its own disconnect request. The stack then reports the close as usual. */
bool shim_acl_disconnect(const uint8_t peer[6])
{
    BD_ADDR addr;
    memcpy(addr, peer, sizeof(addr));
    tACL_CONN *acl = btm_bda_to_acl(addr, BT_TRANSPORT_BR_EDR);
    if (!acl) {
        return false;
    }
    uint8_t p[3] = {(uint8_t)(acl->hci_handle & 0xFF), (uint8_t)(acl->hci_handle >> 8), HCI_ERR_PEER_USER};
    return shim_hci_command(0x0406, p, 3, NULL); /* Disconnect */
}

void shim_set_default_policy(uint16_t policy)
{
    BTM_SetDefaultLinkPolicy(policy);
}

/* IDF's BIAS countermeasure (btm_sec.c, btm_sec_execute_procedure): for a peer without Secure
 * Connections, every incoming L2CAP connection first clears BTM_SEC_AUTHENTICATED and starts a fresh
 * HCI Authentication_Requested, unless the ACL record has BTM_ACL_LEGACY_AUTH_SELF ("we authenticated
 * the peer ourselves"). The Switch authenticates us (SSP or its link key check) and never asks us to
 * authenticate it, so the flag stays clear and the control channel (PSM 0x11) waits about 30 ms for the
 * extra authentication. The Switch sends the interrupt channel request (PSM 0x13) 10 ms after the
 * control one, the HID device rejects it ("incoming INTR without CTRL") and the Switch drops the link.
 * Setting the flag ourselves skips the extra authentication. SSP is mutual by construction (the
 * authentication that just ran covered both sides), so for a fresh pairing the flag is accurate. */
void shim_mark_peer_authenticated(const uint8_t peer[6])
{
    BD_ADDR addr;
    memcpy(addr, peer, sizeof(addr));
    tACL_CONN *acl = btm_bda_to_acl(addr, BT_TRANSPORT_BR_EDR);
    if (acl) {
        btm_sec_update_legacy_auth_state(acl, BTM_ACL_LEGACY_AUTH_SELF);
    }
}

/* The stack resets the flag when the link key is notified (btm_sec_link_key_notification, BTU task),
 * then calls btm_cb.api.p_auth_complete_callback (BTA's, which queues the event to the BTC task and
 * our GAP callback). Setting the flag from that GAP callback would race the Switch's L2CAP requests,
 * about 20 ms later; so wrap the BTM callback and set it right after the reset, in the same task. */
static tBTM_AUTH_COMPLETE_CALLBACK *s_orig_auth_complete;

static UINT8 auth_complete_wrap(BD_ADDR bd_addr, DEV_CLASS dev_class, tBTM_BD_NAME bd_name, int result)
{
    UINT8 rc = s_orig_auth_complete ? s_orig_auth_complete(bd_addr, dev_class, bd_name, result) : 0;
    if (result == HCI_SUCCESS) {
        shim_mark_peer_authenticated(bd_addr);
    }
    return rc;
}

bool shim_install_auth_complete_hook(void)
{
    if (!btm_cb.api.p_auth_complete_callback) {
        return false; /* BTM has no callback yet: nothing to wrap */
    }
    if (btm_cb.api.p_auth_complete_callback != auth_complete_wrap) {
        s_orig_auth_complete = btm_cb.api.p_auth_complete_callback;
        btm_cb.api.p_auth_complete_callback = auth_complete_wrap;
    }
    return true;
}

/* Raw HCI command with its own completion callback, carried in the command's metadata context (the HCI
 * layer hands it back to hci_complete / hci_status; transmit_command itself ignores its callback
 * arguments and reads the metadata, hci_layer.c:262). The stack's BTM layer only tells what it asked
 * for, not what the controller accepted; this is the read-back. */
static void hci_complete(BT_HDR *response, void *context)
{
    shim_hci_cb_t cb = (shim_hci_cb_t)context;
    /* data: event code, length, num commands, opcode (2, LE), status, return parameters */
    const uint8_t *p = response->data + response->offset;
    if (response->len >= 6 && cb) {
        uint16_t opcode = (uint16_t)(p[3] | (p[4] << 8));
        cb(opcode, p[5], p + 6, (uint8_t)(response->len - 6));
    }
    osi_free(response); /* the callback owns the event, as btu_hcif_command_complete_evt_on_task does */
}

static void hci_status(uint8_t status, BT_HDR *command, void *context)
{
    shim_hci_cb_t cb = (shim_hci_cb_t)context;
    if (status != 0 && cb) {
        cb(0, status, NULL, 0); /* command status event with an error: the opcode is not at hand */
    }
    (void)command;
}

bool shim_hci_command(uint16_t opcode, const uint8_t *params, uint8_t len, shim_hci_cb_t cb)
{
    BT_HDR *buf = HCI_GET_CMD_BUF(len);
    if (!buf) {
        return false;
    }
    hci_cmd_metadata_t *meta = HCI_GET_CMD_METAMSG(buf);
    uint8_t *pp = (uint8_t *)(buf + 1);
    buf->len = HCIC_PREAMBLE_SIZE + len;
    buf->offset = 0;
    meta->context = (void *)cb;
    meta->command_complete_cb = hci_complete;
    meta->command_status_cb = hci_status;
    meta->opcode = opcode;
    UINT16_TO_STREAM(pp, opcode);
    UINT8_TO_STREAM(pp, len);
    if (len) {
        memcpy(pp, params, len);
    }
    hci_layer_get_interface()->transmit_command(buf, hci_complete, hci_status, (void *)cb);
    return true;
}

void shim_read_visibility(shim_visibility_t *v)
{
    v->disc_mode = BTM_ReadDiscoverability(&v->inq_window, &v->inq_interval);
    v->conn_mode = BTM_ReadConnectability(&v->page_window, &v->page_interval);
    const uint8_t *c = BTM_ReadDeviceClass();
    v->cod = ((uint32_t)c[0] << 16) | ((uint32_t)c[1] << 8) | c[2];
}
