/*
 * Glue to Bluedroid internals (see bt_btc.h). This file is built with the bt component's private
 * include directories (src/CMakeLists.txt); no other file of the firmware includes stack headers.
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
 */
#include "bt_btc.h"

#include <string.h>

#include "bta/bta_sys.h"
#include "btc/btc_task.h"
#include "btc/btc_alarm.h" /* needs btc_msg_t from btc_task.h */
#include "stack/hcidefs.h"

/* HCI_ENABLE_* (stack/hcidefs.h): hold 0x0002, sniff 0x0004, park 0x0008. */
#define SNIFF_POLICY_BITS (HCI_ENABLE_SNIFF_MODE | HCI_ENABLE_PARK_MODE | HCI_ENABLE_HOLD_MODE)

extern void BTM_SetDefaultLinkPolicy(UINT16 settings);

bool bt_btc_run(void (*fn)(void *), void *arg)
{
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

void bt_btc_set_peer_sniff(bool allow, const uint8_t peer[6])
{
    BD_ADDR addr;
    memcpy(addr, peer, sizeof(addr));
    if (allow) {
        bta_sys_set_policy(BTA_ID_HD, SNIFF_POLICY_BITS, addr);
    } else {
        bta_sys_clear_policy(BTA_ID_HD, SNIFF_POLICY_BITS, addr);
    }
}

void bt_btc_set_default_policy(uint16_t policy)
{
    BTM_SetDefaultLinkPolicy(policy);
}
