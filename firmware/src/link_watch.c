#include "link_watch.h"

void link_watch_reset(link_watch_t *w, uint32_t now_ms, uint32_t accepted)
{
    w->healthy_ms = now_ms;
    w->window_ms = now_ms;
    w->window_base = accepted;
    w->stage = 0;
    w->active = true;
}

link_watch_action_t link_watch_poll(link_watch_t *w, uint32_t now_ms, bool linked, uint32_t accepted,
                                    uint32_t repair_ms, uint32_t disconnect_ms, uint32_t restart_ms)
{
    if (!linked) {
        w->active = false;
        return LINK_WATCH_NONE;
    }
    if (!w->active) {
        link_watch_reset(w, now_ms, accepted);
        return LINK_WATCH_NONE;
    }

    /* Windows of repair_ms: enough reports in one of them (reached early or at its end) is healthy. */
    uint32_t in_window = now_ms - w->window_ms; /* wrap-safe */
    if (accepted - w->window_base >= LINK_WATCH_MIN_REPORTS) {
        if (in_window <= repair_ms) {
            w->healthy_ms = now_ms;
            w->stage = 0;
        }
        w->window_ms = now_ms;
        w->window_base = accepted;
    } else if (in_window > repair_ms) {
        w->window_ms = now_ms;
        w->window_base = accepted;
    }

    uint32_t stalled = now_ms - w->healthy_ms;
    if (w->stage < 3 && stalled >= restart_ms) {
        w->stage = 3;
        return LINK_WATCH_RESTART;
    }
    if (w->stage < 2 && stalled >= disconnect_ms) {
        w->stage = 2;
        return LINK_WATCH_DISCONNECT;
    }
    if (w->stage < 1 && stalled >= repair_ms) {
        w->stage = 1;
        return LINK_WATCH_REPAIR;
    }
    return LINK_WATCH_NONE;
}
