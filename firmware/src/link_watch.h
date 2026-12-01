/*
 * Stuck-link watchdog: decides what to do when the Bluetooth link is up but 0x30 reports hardly get
 * through. Pure C, no ESP-IDF dependency (unit tested on the host).
 *
 * Seen on a Switch 2: after a link power-mode change Bluedroid's BTM power manager can stay in
 * "pending" for ever (the controller never sent the mode-change event), L2CAP then sends nothing on
 * the link, every report is refused and the Switch, which gets nothing, never runs the handshake. The
 * watchdog is cause-agnostic: it only looks at progress (the count of accepted 0x30 reports) and
 * escalates, each step one stage more drastic:
 *   1. REPAIR     after repair_ms without a healthy window: fix the stack's power-mode state;
 *   2. DISCONNECT after disconnect_ms: drop the ACL link (the normal reconnect follows);
 *   3. RESTART    after restart_ms: the link is still there, restart the firmware.
 * A window of repair_ms is healthy when at least LINK_WATCH_MIN_REPORTS reports were accepted in it
 * (a real stream is 60 to 250 a second; a link that lets two a second through is not working). A
 * healthy window ends the spell. Each stage is returned once per spell. The thresholds must be longer
 * than the deliberate pauses (first report delay, sniff pause: about 350 ms) to be safe.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#define LINK_WATCH_MIN_REPORTS 10

typedef enum {
    LINK_WATCH_NONE = 0,
    LINK_WATCH_REPAIR,
    LINK_WATCH_DISCONNECT,
    LINK_WATCH_RESTART,
} link_watch_action_t;

typedef struct {
    uint32_t healthy_ms;   /* end of the last healthy window, or the start of the spell */
    uint32_t window_ms;    /* start of the current window */
    uint32_t window_base;  /* accepted count at the start of the current window */
    uint8_t stage;         /* stages already returned in this spell (0..3) */
    bool active;           /* a spell is running (the link was linked at the last poll) */
} link_watch_t;

/* A new connection at now_ms: starts a spell. accepted is the running count of accepted 0x30
 * reports (it need not be 0). */
void link_watch_reset(link_watch_t *w, uint32_t now_ms, uint32_t accepted);

/* Poll now and then (every 100 to 500 ms). linked: the link is up and not closing; when it is not,
 * the watchdog sleeps and starts a new spell the next time it is. accepted: the running count of
 * accepted 0x30 reports. Returns the stage to run now, or LINK_WATCH_NONE. Times wrap safely. */
link_watch_action_t link_watch_poll(link_watch_t *w, uint32_t now_ms, bool linked, uint32_t accepted,
                                    uint32_t repair_ms, uint32_t disconnect_ms, uint32_t restart_ms);
