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

/* Default link policy for new ACL links (BTM_SetDefaultLinkPolicy). Call from the BTC task. */
void bt_btc_set_default_policy(uint16_t policy);
