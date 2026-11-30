#include "pace.h"

uint32_t pace_gap_wait_us(uint32_t now_us, uint32_t last_send_us, uint32_t gap_ms)
{
    if (last_send_us == 0) {
        return 0;
    }
    uint32_t elapsed = now_us - last_send_us;
    if ((int32_t)elapsed < 0) {
        return 0; /* far in the past (the 32-bit clock wrapped past half its range) */
    }
    uint32_t gap_us = gap_ms * 1000u;
    return elapsed >= gap_us ? 0 : gap_us - elapsed;
}

uint32_t pace_arrival_wait_us(uint32_t now_us, uint32_t last_send_us, uint32_t gap_ms, uint32_t keepalive_ms,
                              bool pending)
{
    uint32_t span_ms = (pending || keepalive_ms < gap_ms) ? gap_ms : keepalive_ms;
    return pace_gap_wait_us(now_us, last_send_us, span_ms);
}

uint32_t pace_tick_due_us(uint32_t prev_tick_us, uint32_t gap_ms)
{
    return prev_tick_us + gap_ms * 1000u;
}

uint32_t pace_tick_wait_us(uint32_t due_us, uint32_t now_us)
{
    int32_t left = (int32_t)(due_us - now_us);
    return left > 0 ? (uint32_t)left : 0;
}

uint32_t pace_tick_advance(uint32_t due_us, uint32_t now_us)
{
    return (int32_t)(now_us - due_us) > 0 ? now_us : due_us;
}

uint32_t pace_hold_wait_us(int64_t now_us, uint32_t hold_until_ms)
{
    uint32_t now_ms = (uint32_t)(now_us / 1000);
    int32_t left_ms = (int32_t)(hold_until_ms - now_ms);
    if (left_ms <= 0) {
        return 0;
    }
    return (uint32_t)left_ms * 1000u - (uint32_t)(now_us % 1000);
}

uint32_t pace_max_wait_us(uint32_t a, uint32_t b)
{
    return a > b ? a : b;
}

uint32_t pace_gap_after_refusal(uint32_t gap_ms, uint32_t max_ms)
{
    if (gap_ms >= max_ms) {
        return max_ms;
    }
    return gap_ms * 2 > max_ms ? max_ms : gap_ms * 2;
}

uint32_t pace_gap_after_good_streak(uint32_t gap_ms, uint32_t floor_ms)
{
    uint32_t half = gap_ms / 2;
    return half < floor_ms ? floor_ms : half;
}

void pace_backoff_reset(pace_backoff_t *b, uint32_t floor_ms)
{
    b->gap_ms = floor_ms;
    b->has_doubling = false;
    b->doubled_at_us = 0;
    b->has_quiet = false;
    b->quiet_from_us = 0;
}

bool pace_backoff_on_refusal(pace_backoff_t *b, uint32_t call_us, uint32_t now_us, uint32_t max_ms,
                             uint32_t window_ms)
{
    bool count = true;
    if (b->has_doubling) {
        bool before = (int32_t)(call_us - b->doubled_at_us) < 0; /* made before the last doubling */
        uint32_t since = now_us - b->doubled_at_us;
        bool inside = since < window_ms * 1000u;                  /* reported within the window */
        count = !before && !inside;
    }
    b->has_quiet = true;
    b->quiet_from_us = now_us; /* any refusal, counted or not, restarts the quiet timer */
    if (!count || b->gap_ms >= max_ms) {
        return false;
    }
    b->gap_ms = pace_gap_after_refusal(b->gap_ms, max_ms);
    b->has_doubling = true;
    b->doubled_at_us = now_us;
    return true;
}

bool pace_backoff_recover(pace_backoff_t *b, uint32_t now_us, uint32_t floor_ms, uint32_t recover_ms)
{
    if (b->gap_ms <= floor_ms) {
        b->gap_ms = floor_ms;
        b->has_doubling = false; /* nothing left to compare against: also keeps the stamp young */
        b->has_quiet = false;
        return false;
    }
    if (!b->has_quiet) {
        b->has_quiet = true;
        b->quiet_from_us = now_us;
        return false;
    }
    if ((uint32_t)(now_us - b->quiet_from_us) < recover_ms * 1000u) {
        return false;
    }
    b->gap_ms = pace_gap_after_good_streak(b->gap_ms, floor_ms);
    b->quiet_from_us = now_us; /* the next step needs another quiet spell */
    if (b->gap_ms <= floor_ms) {
        b->has_doubling = false;
        b->has_quiet = false;
    }
    return true;
}

uint32_t pace_period_update(uint32_t period_us, uint32_t dt_us)
{
    if (dt_us < 500u || dt_us > 20000u) {
        return period_us;
    }
    if (period_us == 0) {
        return dt_us;
    }
    int32_t step = ((int32_t)dt_us - (int32_t)period_us) / 8;
    return (uint32_t)((int32_t)period_us + step);
}

uint32_t pace_align_wait_us(pace_align_t *st, uint32_t now_us, uint32_t arrival_us, uint32_t period_us,
                            uint32_t min_age_us, uint32_t max_defer_us, uint32_t settle_us)
{
    if (st->armed && st->frame_us == arrival_us) {
        int32_t left = (int32_t)(st->deadline_us - now_us);
        return left > 0 ? (uint32_t)left : 0;
    }
    st->armed = false;
    if (period_us == 0 || max_defer_us == 0) {
        return 0;
    }
    int32_t age = (int32_t)(now_us - arrival_us);
    if (age < 0) {
        age = 0;
    }
    if ((uint32_t)age < (min_age_us ? min_age_us : period_us / 2)) {
        return 0; /* fresh enough: send it */
    }
    int32_t rem = (int32_t)period_us - age; /* until the next INPUT is due */
    if (rem > (int32_t)max_defer_us) {
        return 0;
    }
    int32_t wait = rem + (int32_t)settle_us;
    if (wait <= 0) {
        return 0; /* the next INPUT is already overdue by more than the settle time */
    }
    if (wait > (int32_t)max_defer_us) {
        wait = (int32_t)max_defer_us;
    }
    st->armed = true;
    st->frame_us = arrival_us;
    st->deadline_us = now_us + (uint32_t)wait;
    return (uint32_t)wait;
}
