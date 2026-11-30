/*
 * Timing rules of the 0x30 send task. Pure C, no ESP-IDF dependency (unit tested on the host).
 *
 * Times are microseconds of esp_timer truncated to 32 bits (wrap-safe differences, good for
 * spans under 35 minutes); hold times are milliseconds. A "last send" of 0 means nothing was sent
 * yet since the link opened.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

/*
 * Microseconds from now until the min gap since the last accepted send has ended. 0 = a report
 * may go out now (also when nothing was sent yet, or the last send is too old for the 32-bit
 * clock to tell).
 */
uint32_t pace_gap_wait_us(uint32_t now_us, uint32_t last_send_us, uint32_t gap_ms);

/*
 * Send mode 1 (on arrival): microseconds until the next report may go out.
 *  - an INPUT frame is waiting (pending): when the min gap has ended, which is at once if the gap
 *    already ended before the frame arrived (send on arrival), else at the end of the gap;
 *  - nothing is waiting: a keep-alive of the old state, due max(gap, keepalive) after the last send,
 *    so that a frame arriving just after the gap ends is still sent on arrival instead of the
 *    keep-alive taking the slot (with a keep-alive due exactly at the gap's end, mode 1 would be
 *    mode 0).
 */
uint32_t pace_arrival_wait_us(uint32_t now_us, uint32_t last_send_us, uint32_t gap_ms, uint32_t keepalive_ms,
                              bool pending);

/*
 * Send mode 0 and the handshake (fixed cadence): the tick after prev_tick_us is due at
 * prev_tick_us + gap. pace_tick_wait_us is the time left until then (0 when due), and
 * pace_tick_advance is the new "previous tick" once it has fired: the due time, or now when
 * the task was late, so that a late tick never makes the next one come sooner than a gap after it.
 */
uint32_t pace_tick_due_us(uint32_t prev_tick_us, uint32_t gap_ms);
uint32_t pace_tick_wait_us(uint32_t due_us, uint32_t now_us);
uint32_t pace_tick_advance(uint32_t due_us, uint32_t now_us);

/* Time left until a millisecond hold (s_hold_until_ms) ends, 0 when it has. now_us is esp_timer time. */
uint32_t pace_hold_wait_us(int64_t now_us, uint32_t hold_until_ms);

/* The bigger of two waits. */
uint32_t pace_max_wait_us(uint32_t a, uint32_t b);

/* Gap after the stack refused a report: doubled, at most max_ms. */
uint32_t pace_gap_after_refusal(uint32_t gap_ms, uint32_t max_ms);

/* Gap after a quiet spell: halved, never below floor_ms (the configured min gap). */
uint32_t pace_gap_after_good_streak(uint32_t gap_ms, uint32_t floor_ms);

/*
 * ---- congestion back-off of the gap ----
 *
 * Bluedroid refuses every send while the L2CAP channel is congested (HID_CONN_FLAGS_CONGESTED), so
 * one congestion spell produces a burst of refusals, one per send attempt. The back-off must react
 * to the spell, not to each refusal:
 *  - the gap doubles at most once per window: a refusal of a send made before the last doubling,
 *    or arriving within window_ms of it, only counts as "still refused" (no new doubling);
 *  - every refusal restarts the quiet timer; the gap halves toward the configured floor after
 *    recover_ms without a refusal, and again after each further recover_ms.
 * Times are 32-bit microseconds (same clock as the rest of this file).
 */
typedef struct {
    uint32_t gap_ms;        /* effective gap: floor .. max */
    bool has_doubling;
    uint32_t doubled_at_us; /* when the gap last doubled (valid with has_doubling) */
    bool has_quiet;
    uint32_t quiet_from_us; /* last refusal or last halving: the quiet timer starts here */
} pace_backoff_t;

/* No back-off: gap = floor_ms. Also the reaction to a changed configured gap. */
void pace_backoff_reset(pace_backoff_t *b, uint32_t floor_ms);

/*
 * A 0x30 send was refused. call_us is when that send was made, now_us when the refusal was
 * reported. Returns true when the gap doubled by it. Always restarts the quiet timer.
 */
bool pace_backoff_on_refusal(pace_backoff_t *b, uint32_t call_us, uint32_t now_us, uint32_t max_ms,
                             uint32_t window_ms);

/* Call often (every send-task pass). Returns true when the gap halved just now. */
bool pace_backoff_recover(pace_backoff_t *b, uint32_t now_us, uint32_t floor_ms, uint32_t recover_ms);

/*
 * ---- arrival alignment ----
 *
 * With the gap longer than the INPUT period P, the age of the frame a report carries is whatever
 * phase the first send happened to hit, and it stays there (up to P of lag, forever). When a
 * frame is pending, the gap is over, and the frame is already old (min_age), the next INPUT is due
 * within P - age: waiting for it (at most max_defer) sends a frame of age near 0 instead. The
 * cadence is unchanged or slower, never faster than the gap.
 *
 * Why the trigger age must be low: after an aligned send the next send is gap-driven, and every
 * cycle adds the timer / wake / build latency (50..150 us) to the phase, so the age creeps up by
 * that much per report. Correcting only at P/2 (2 ms at 250 Hz) leaves the age sawing between 0
 * and 2 ms (average about 1 ms in test_pace.c); correcting at about 0.6 ms keeps it under 0.5 ms
 * on average for the price of one extra wait of up to P per five or six reports.
 */

/* EWMA (1/8) of the INPUT interval: period_us is the current estimate (0 = none), dt_us the time
 * since the previous INPUT. Samples under 0.5 ms (two frames in one read) or over 20 ms (the pad
 * went quiet) are ignored. Returns the new estimate. */
uint32_t pace_period_update(uint32_t period_us, uint32_t dt_us);

typedef struct {
    bool armed;            /* a deferral for frame_us is running */
    uint32_t frame_us;     /* arrival time of the frame being deferred for */
    uint32_t deadline_us;  /* send at the latest then, whatever arrives */
} pace_align_t;

/*
 * How long to wait before sending the pending frame that arrived at arrival_us, 0 = send now. Call
 * only when the gap and any hold have ended. period_us is the INPUT period estimate (0 = unknown:
 * send now). On the first call for a frame it decides and arms the deadline: it waits when the
 * frame's age a is at least min_age_us (0 = period/2) and period - a <= max_defer_us, for
 * min(period - a + settle_us, max_defer_us); later calls for the same frame return the time left,
 * so one frame is never deferred for longer than that. A newer INPUT frame has a new arrival_us,
 * is fresh, and goes out at once.
 */
uint32_t pace_align_wait_us(pace_align_t *st, uint32_t now_us, uint32_t arrival_us, uint32_t period_us,
                            uint32_t min_age_us, uint32_t max_defer_us, uint32_t settle_us);
