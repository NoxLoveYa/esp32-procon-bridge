#include <stdint.h>
#include <unity.h>

#include "pace.h"

void setUp(void) {}
void tearDown(void) {}

/* ---- min gap (send mode 1) ---- */

void test_gap_wait_counts_down_to_zero(void)
{
    TEST_ASSERT_EQUAL_UINT32(8000, pace_gap_wait_us(1000000, 1000000, 8)); /* just sent */
    TEST_ASSERT_EQUAL_UINT32(4000, pace_gap_wait_us(1004000, 1000000, 8)); /* 4 ms later */
    TEST_ASSERT_EQUAL_UINT32(1, pace_gap_wait_us(1007999, 1000000, 8));
    TEST_ASSERT_EQUAL_UINT32(0, pace_gap_wait_us(1008000, 1000000, 8));    /* exactly at the end: go */
    TEST_ASSERT_EQUAL_UINT32(0, pace_gap_wait_us(1050000, 1000000, 8));
}

void test_gap_wait_nothing_sent_yet_goes_now(void)
{
    TEST_ASSERT_EQUAL_UINT32(0, pace_gap_wait_us(123456, 0, 8));
}

void test_gap_wait_survives_clock_wrap(void)
{
    /* last send 2 ms before the 32-bit clock wraps, now 3 ms after: 5 ms elapsed of 8 */
    TEST_ASSERT_EQUAL_UINT32(3000, pace_gap_wait_us(3000, 0xFFFFFFFFu - 1999u, 8));
}

void test_gap_wait_last_send_ahead_of_now_does_not_block(void)
{
    /* a last-send stamp slightly ahead of "now" (clock skew between two reads) must not wait for ever */
    TEST_ASSERT_EQUAL_UINT32(0, pace_gap_wait_us(1000, 2000, 8));
}

void test_gap_wait_follows_the_configured_gap(void)
{
    TEST_ASSERT_EQUAL_UINT32(1000, pace_gap_wait_us(1000000 + 14000, 1000000, 15));
    TEST_ASSERT_EQUAL_UINT32(0, pace_gap_wait_us(1000000 + 14000, 1000000, 8));
    TEST_ASSERT_EQUAL_UINT32(99000, pace_gap_wait_us(1001000, 1000000, 100));
}

/* ---- on arrival: pending frame vs keep-alive ---- */

void test_arrival_pending_frame_goes_when_gap_ends(void)
{
    /* the frame arrived inside the gap: sent when the gap ends */
    TEST_ASSERT_EQUAL_UINT32(4000, pace_arrival_wait_us(1004000, 1000000, 8, 15, true));
    /* gap already over: sent at once (on arrival) */
    TEST_ASSERT_EQUAL_UINT32(0, pace_arrival_wait_us(1009000, 1000000, 8, 15, true));
}

void test_arrival_keepalive_waits_longer_than_the_gap(void)
{
    /* no pending frame: a late frame can still be sent on arrival, so the keep-alive is due later */
    TEST_ASSERT_EQUAL_UINT32(7000, pace_arrival_wait_us(1008000, 1000000, 8, 15, false));
    TEST_ASSERT_EQUAL_UINT32(1, pace_arrival_wait_us(1014999, 1000000, 8, 15, false));
    TEST_ASSERT_EQUAL_UINT32(0, pace_arrival_wait_us(1015000, 1000000, 8, 15, false));
}

void test_arrival_keepalive_never_sooner_than_the_gap(void)
{
    /* gap above the keep-alive pace: the gap rules */
    TEST_ASSERT_EQUAL_UINT32(5000, pace_arrival_wait_us(1015000, 1000000, 20, 15, false));
    TEST_ASSERT_EQUAL_UINT32(5000, pace_arrival_wait_us(1015000, 1000000, 20, 15, true));
}

void test_arrival_first_send_after_connect_is_immediate(void)
{
    TEST_ASSERT_EQUAL_UINT32(0, pace_arrival_wait_us(555, 0, 8, 15, true));
    TEST_ASSERT_EQUAL_UINT32(0, pace_arrival_wait_us(555, 0, 8, 15, false));
}

/* Defaults of config.h (PROCON_ALIGN_MIN_AGE_US / PROCON_ALIGN_MAX_DEFER_US) and the first proposal. */
#define ALIGN_MIN 600
#define ALIGN_MAX 3500

typedef struct {
    int sends;
    uint32_t max_wait_us;   /* longest wait of a carried frame */
    uint64_t sum_wait_us;
    int carried;            /* sends that carried a frame not sent before */
    uint32_t min_interval_us; /* shortest time between two sends (UINT32_MAX with fewer than two) */
} sim_t;

typedef struct {
    uint32_t input_us;   /* nominal INPUT period, frames from t = 3000 */
    uint32_t jitter_us;  /* each arrival is off by a uniform value in +-jitter_us */
    uint32_t delta_min_us; /* latency from an event (INPUT parsed, timer fired) to the send task's */
    uint32_t delta_max_us; /* decision: wake-up, timer and report-build time */
    uint32_t gap_ms;
    uint32_t last0;      /* the previous report went out at this time */
    bool align;          /* arrival alignment on (PROCON_ALIGN_TO_ARRIVAL) */
    uint32_t min_age_us; /* PROCON_ALIGN_MIN_AGE_US (0 = period/2) */
    uint32_t max_defer_us; /* PROCON_ALIGN_MAX_DEFER_US */
} sim_cfg_t;

static uint32_t s_rng;

static uint32_t rnd(void)
{
    s_rng ^= s_rng << 13;
    s_rng ^= s_rng >> 17;
    s_rng ^= s_rng << 5;
    return s_rng;
}

static uint32_t latency(const sim_cfg_t *c)
{
    return c->delta_max_us > c->delta_min_us ? c->delta_min_us + rnd() % (c->delta_max_us - c->delta_min_us + 1)
                                              : c->delta_min_us;
}

/* Arrival time of frame k: nominal grid plus jitter, never before the previous arrival. */
static uint32_t frame_time(const sim_cfg_t *c, uint32_t k, uint32_t prev)
{
    int64_t t = 3000 + (int64_t)k * c->input_us;
    if (c->jitter_us) {
        t += (int64_t)(rnd() % (2 * c->jitter_us + 1)) - (int64_t)c->jitter_us;
    }
    return t <= (int64_t)prev ? prev + 1 : (uint32_t)t;
}

/* The send task's decision loop over 2 s in 1 us steps, as bt_hid.c runs it: an INPUT frame arriving
 * (parsed at its time, period estimate updated) wakes the task delta later; a wait ends delta after
 * its deadline (timer + wake-up); on waking it asks pace_arrival_wait_us, then the alignment, and
 * sends when both say 0. Wait = arrival of the newest frame to its send call. */
static sim_t simulate_cfg(const sim_cfg_t *c)
{
    sim_t r = {0, 0, 0, 0, UINT32_MAX};
    s_rng = 2463534242u;
    uint32_t last = c->last0;
    uint32_t period = 0, prev_arrival = 0;
    bool have_prev = false;
    uint32_t newest_arrival = 0;
    int pending = 0;
    uint32_t k = 0;
    uint32_t next_arrival = frame_time(c, k, 0);
    while (next_arrival <= c->last0) { /* frames before the run starts are not simulated */
        next_arrival = frame_time(c, ++k, next_arrival);
    }
    bool has_wake = true;
    uint32_t wake_at = c->last0 + 1;
    uint32_t prev_send = 0;
    pace_align_t align = {0};
    for (uint32_t now = c->last0 + 1; now < 2000000; now++) {
        if (now == next_arrival) {
            if (have_prev) {
                period = pace_period_update(period, now - prev_arrival);
            }
            prev_arrival = now;
            have_prev = true;
            newest_arrival = now;
            pending = 1;
            uint32_t wake = now + latency(c);
            if (!has_wake || (int32_t)(wake - wake_at) < 0) {
                has_wake = true;
                wake_at = wake;
            }
            next_arrival = frame_time(c, ++k, now);
        }
        if (has_wake && (int32_t)(now - wake_at) >= 0) {
            has_wake = false;
            uint32_t w = pace_arrival_wait_us(now, last, c->gap_ms, 15, pending);
            if (w == 0 && pending && c->align) {
                w = pace_align_wait_us(&align, now, newest_arrival, period, c->min_age_us, c->max_defer_us, 300);
            }
            if (w > 0) {
                has_wake = true;
                wake_at = now + w + latency(c);
                continue;
            }
            align.armed = false;
            if (pending) {
                uint32_t age = now - newest_arrival;
                r.sum_wait_us += age;
                r.carried++;
                if (age > r.max_wait_us) {
                    r.max_wait_us = age;
                }
            }
            if (prev_send && now - prev_send < r.min_interval_us) {
                r.min_interval_us = now - prev_send;
            }
            prev_send = now;
            pending = 0;
            last = now;
            r.sends++;
            has_wake = true; /* the loop looks again: next wait */
            wake_at = now + 1;
        }
    }
    return r;
}

/* No latency, no jitter, no alignment: the exact model of the first tests. */
static sim_t simulate(uint32_t input_us, uint32_t gap_ms, uint32_t last0)
{
    sim_cfg_t c = {input_us, 0, 0, 0, gap_ms, last0, false, 0, 0};
    return simulate_cfg(&c);
}

void test_simulation_250hz_gap8_sends_every_8ms_and_waits_at_most_one_input_period(void)
{
    /* The previous report went out at 1000: the gap ends at 9000, when the newest frame is the one
     * from 7000 (2 ms old). The cadence then stays on that phase. */
    sim_t s = simulate(4000, 8, 1000);
    TEST_ASSERT_TRUE(s.sends >= 248 && s.sends <= 250); /* one send per 8 ms (a keep-alive never fires) */
    TEST_ASSERT_EQUAL_INT(s.sends, s.carried);          /* every send carries a pending frame */
    TEST_ASSERT_EQUAL_UINT32(2000, s.max_wait_us);      /* the cadence stays on this phase */
    TEST_ASSERT_TRUE(s.max_wait_us <= 4000);
}

void test_simulation_gap_below_the_input_period_sends_every_frame_on_arrival(void)
{
    /* gap 3 ms, frames every 4 ms: after the first report every frame goes out the moment it arrives */
    sim_t s = simulate(4000, 3, 1000);
    TEST_ASSERT_TRUE(s.sends >= 497 && s.sends <= 500);
    TEST_ASSERT_EQUAL_INT(s.sends, s.carried);
    TEST_ASSERT_EQUAL_UINT32(1000, s.max_wait_us);   /* only the first one waited (for the gap) */
    TEST_ASSERT_EQUAL_UINT64(1000, s.sum_wait_us);
}

void test_simulation_quiet_pad_gets_keepalives_at_15ms(void)
{
    /* no frame for the whole run (period beyond the run): keep-alives only, one per 15 ms */
    sim_t s = simulate(4000000u, 8, 1000);
    TEST_ASSERT_TRUE(s.sends >= 132 && s.sends <= 134); /* 2 s / 15 ms */
}

/* ---- arrival alignment ---- */

void test_period_update_converges_and_ignores_outliers(void)
{
    TEST_ASSERT_EQUAL_UINT32(4000, pace_period_update(0, 4000)); /* first sample */
    uint32_t p = 4000;
    for (int i = 0; i < 40; i++) {
        p = pace_period_update(p, 4100);
    }
    TEST_ASSERT_TRUE(p >= 4090 && p <= 4100);
    TEST_ASSERT_EQUAL_UINT32(4000, pace_period_update(4000, 300));    /* two frames in one read */
    TEST_ASSERT_EQUAL_UINT32(4000, pace_period_update(4000, 499));
    TEST_ASSERT_EQUAL_UINT32(4000, pace_period_update(4000, 20001));  /* the pad went quiet */
    TEST_ASSERT_EQUAL_UINT32(4000, pace_period_update(4000, 4000));
    TEST_ASSERT_EQUAL_UINT32(0, pace_period_update(0, 300));          /* still unknown */
    TEST_ASSERT_EQUAL_UINT32(3875, pace_period_update(4000, 3000));   /* 1/8 of the step */
}

void test_align_waits_for_the_next_input_when_the_frame_is_half_a_period_old(void)
{
    pace_align_t st = {0};
    /* P 4000, frame 2000 old: next INPUT in 2000, +300 settle, capped at 2000 */
    TEST_ASSERT_EQUAL_UINT32(2000, pace_align_wait_us(&st, 9000, 7000, 4000, 0, 2000, 300));
    TEST_ASSERT_TRUE(st.armed);
    /* frame 2500 old: 1500 left + 300 */
    pace_align_t st2 = {0};
    TEST_ASSERT_EQUAL_UINT32(1800, pace_align_wait_us(&st2, 9500, 7000, 4000, 0, 2000, 300));
    /* frame 3600 old: 400 + 300 */
    pace_align_t st3 = {0};
    TEST_ASSERT_EQUAL_UINT32(700, pace_align_wait_us(&st3, 10600, 7000, 4000, 0, 2000, 300));
}

void test_align_sends_a_fresh_frame_at_once(void)
{
    pace_align_t st = {0};
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st, 7100, 7000, 4000, 0, 2000, 300));  /* 100 old */
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st, 8999, 7000, 4000, 0, 2000, 300));  /* just under P/2 */
    TEST_ASSERT_FALSE(st.armed);
}

void test_align_does_not_wait_when_the_next_input_is_too_far(void)
{
    pace_align_t st = {0};
    /* P 10 ms (a slow pad), frame 5 ms old: next one in 5 ms > max defer 2 ms: send */
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st, 12000, 7000, 10000, 0, 2000, 300));
    /* but 8 ms old: 2 ms left, wait */
    TEST_ASSERT_EQUAL_UINT32(2000, pace_align_wait_us(&st, 15000, 7000, 10000, 0, 2000, 300));
}

void test_align_unknown_period_or_zero_max_defer_never_waits(void)
{
    pace_align_t st = {0};
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st, 9000, 7000, 0, 0, 2000, 300));
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st, 9000, 7000, 4000, 0, 0, 300));
}

void test_align_overdue_input_sends_the_pending_frame(void)
{
    pace_align_t st = {0};
    /* the frame is 4400 old (P 4000): the next INPUT is 400 overdue, more than the 300 settle */
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st, 11400, 7000, 4000, 0, 2000, 300));
    /* 4100 old: 100 overdue: still within the settle margin, wait 200 */
    TEST_ASSERT_EQUAL_UINT32(200, pace_align_wait_us(&st, 11100, 7000, 4000, 0, 2000, 300));
}

void test_align_deadline_is_fixed_per_frame_and_a_new_frame_resets_it(void)
{
    pace_align_t st = {0};
    TEST_ASSERT_EQUAL_UINT32(2000, pace_align_wait_us(&st, 9000, 7000, 4000, 0, 2000, 300)); /* deadline 11000 */
    TEST_ASSERT_EQUAL_UINT32(1500, pace_align_wait_us(&st, 9500, 7000, 4000, 0, 2000, 300));
    TEST_ASSERT_EQUAL_UINT32(1, pace_align_wait_us(&st, 10999, 7000, 4000, 0, 2000, 300));
    /* no INPUT came: the deadline sends the pending frame (no new wait is armed for it) */
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st, 11000, 7000, 4000, 0, 2000, 300));
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st, 11500, 7000, 4000, 0, 2000, 300));
    /* a newer frame is a new decision: fresh, sent at once */
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st, 11100, 11050, 4000, 0, 2000, 300));
}

void test_align_survives_clock_wrap(void)
{
    pace_align_t st = {0};
    uint32_t arrival = 0u - 1000u; /* 1 ms before the 32-bit wrap */
    /* now is 1000 after the wrap: the frame is 2000 old */
    TEST_ASSERT_EQUAL_UINT32(2000, pace_align_wait_us(&st, 1000, arrival, 4000, 0, 2000, 300));
    TEST_ASSERT_EQUAL_UINT32(500, pace_align_wait_us(&st, 2500, arrival, 4000, 0, 2000, 300));
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st, 3000, arrival, 4000, 0, 2000, 300));
}

void test_simulation_without_alignment_keeps_the_phase_lock(void)
{
    /* the problem alignment solves: gap 8, pad 4 ms: every report carries a frame ~2 ms old */
    sim_cfg_t c = {4000, 200, 50, 150, 8, 1000, false, 0, 0};
    sim_t s = simulate_cfg(&c);
    TEST_ASSERT_TRUE(s.carried > 200);
    TEST_ASSERT_TRUE(s.sum_wait_us / (uint64_t)s.carried > 1000);
}

void test_align_min_age_sets_the_trigger(void)
{
    pace_align_t st = {0};
    /* min age 600, P 4000: a 500 us old frame goes at once */
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st, 7500, 7000, 4000, 600, 3500, 300));
    /* a 700 us old frame waits for the next INPUT: 3300 + 300 settle, capped at 3500 */
    TEST_ASSERT_EQUAL_UINT32(3500, pace_align_wait_us(&st, 7700, 7000, 4000, 600, 3500, 300));
    /* a 1000 us old frame: 3000 + 300 */
    pace_align_t st2 = {0};
    TEST_ASSERT_EQUAL_UINT32(3300, pace_align_wait_us(&st2, 8000, 7000, 4000, 600, 3500, 300));
    /* with a max defer below period - age the alignment does not start (the 2 ms of the first proposal) */
    pace_align_t st3 = {0};
    TEST_ASSERT_EQUAL_UINT32(0, pace_align_wait_us(&st3, 8000, 7000, 4000, 600, 2000, 300));
}

void test_simulation_the_first_proposal_leaves_a_sawtooth_of_about_a_millisecond(void)
{
    /* trigger at P/2 and a 2 ms defer: the phase creeps up by the timer / wake latency per report
     * until it is pulled back at 2 ms, so the age averages about 1 ms (why config.h has other defaults) */
    sim_cfg_t c = {4000, 200, 50, 150, 8, 1000, true, 0, 2000};
    sim_t s = simulate_cfg(&c);
    uint64_t avg = s.sum_wait_us / (uint64_t)s.carried;
    TEST_ASSERT_TRUE(avg > 600 && avg < 1500);
    TEST_ASSERT_TRUE(s.min_interval_us >= 8000);
}

void test_simulation_alignment_keeps_the_carried_age_under_half_a_ms(void)
{
    /* gap 8 ms, pad 4 ms with +-200 us jitter, 50..150 us of timer/wake/build latency */
    sim_cfg_t c = {4000, 200, 50, 150, 8, 1000, true, ALIGN_MIN, ALIGN_MAX};
    sim_t s = simulate_cfg(&c);
    TEST_ASSERT_TRUE(s.carried > 200);
    TEST_ASSERT_TRUE(s.sum_wait_us / (uint64_t)s.carried < 500);
    TEST_ASSERT_TRUE(s.min_interval_us >= 8000); /* never faster than the min gap */
    TEST_ASSERT_TRUE(s.sends >= 200);            /* and not much slower than 125/s either */
}

void test_simulation_alignment_is_independent_of_the_starting_phase(void)
{
    const uint32_t starts[] = {1000, 1700, 2400, 3100, 3900};
    for (unsigned i = 0; i < sizeof(starts) / sizeof(starts[0]); i++) {
        sim_cfg_t c = {4000, 200, 50, 150, 8, starts[i], true, ALIGN_MIN, ALIGN_MAX};
        sim_t s = simulate_cfg(&c);
        TEST_ASSERT_TRUE(s.carried > 200);
        TEST_ASSERT_TRUE(s.sum_wait_us / (uint64_t)s.carried < 500);
        TEST_ASSERT_TRUE(s.min_interval_us >= 8000);
    }
}

void test_simulation_alignment_without_jitter_sits_at_the_latency(void)
{
    sim_cfg_t c = {4000, 0, 100, 100, 8, 1000, true, ALIGN_MIN, ALIGN_MAX};
    sim_t s = simulate_cfg(&c);
    TEST_ASSERT_TRUE(s.sum_wait_us / (uint64_t)s.carried <= 150);
    TEST_ASSERT_TRUE(s.min_interval_us >= 8000);
}

void test_simulation_alignment_with_other_gaps_never_breaks_the_gap(void)
{
    const uint32_t gaps[] = {4, 6, 8, 9, 12, 15};
    for (unsigned i = 0; i < sizeof(gaps) / sizeof(gaps[0]); i++) {
        sim_cfg_t c = {4000, 200, 50, 150, gaps[i], 1000, true, ALIGN_MIN, ALIGN_MAX};
        sim_t s = simulate_cfg(&c);
        TEST_ASSERT_TRUE(s.min_interval_us >= gaps[i] * 1000u);
        TEST_ASSERT_TRUE(s.max_wait_us <= 5000);
    }
}

void test_simulation_alignment_quiet_pad_still_gets_the_keepalive_pace(void)
{
    /* one frame, then nothing: the alignment must not delay or add sends */
    sim_cfg_t c = {4000000u, 0, 100, 100, 8, 1000, true, ALIGN_MIN, ALIGN_MAX};
    sim_t s = simulate_cfg(&c);
    TEST_ASSERT_TRUE(s.sends >= 131 && s.sends <= 134);
    TEST_ASSERT_TRUE(s.min_interval_us >= 8000);
}

/* ---- fixed cadence (mode 0, handshake) ---- */

void test_tick_due_and_wait(void)
{
    uint32_t due = pace_tick_due_us(1000000, 8);
    TEST_ASSERT_EQUAL_UINT32(1008000, due);
    TEST_ASSERT_EQUAL_UINT32(8000, pace_tick_wait_us(due, 1000000));
    TEST_ASSERT_EQUAL_UINT32(2500, pace_tick_wait_us(due, 1005500));
    TEST_ASSERT_EQUAL_UINT32(0, pace_tick_wait_us(due, 1008000));
    TEST_ASSERT_EQUAL_UINT32(0, pace_tick_wait_us(due, 1020000)); /* late */
}

void test_tick_advance_keeps_the_grid_unless_late(void)
{
    TEST_ASSERT_EQUAL_UINT32(1008000, pace_tick_advance(1008000, 1008000));
    TEST_ASSERT_EQUAL_UINT32(1008000, pace_tick_advance(1008000, 1007000)); /* early wake-up: stay on the grid */
    TEST_ASSERT_EQUAL_UINT32(1030000, pace_tick_advance(1008000, 1030000)); /* late: restart from now, no burst */
}

void test_tick_survives_clock_wrap(void)
{
    uint32_t prev = 0u - 4000u; /* 4 ms before the 32-bit clock wraps */
    uint32_t due = pace_tick_due_us(prev, 8);
    TEST_ASSERT_EQUAL_UINT32(4000, due); /* 4 ms after the wrap */
    TEST_ASSERT_EQUAL_UINT32(4000, pace_tick_wait_us(due, 0));
    TEST_ASSERT_EQUAL_UINT32(8000, pace_tick_wait_us(due, prev)); /* a whole gap before the wrap */
    TEST_ASSERT_EQUAL_UINT32(0, pace_tick_wait_us(due, 4000));
}

/* ---- hold (back-off, sniff pause) ---- */

void test_hold_wait(void)
{
    TEST_ASSERT_EQUAL_UINT32(0, pace_hold_wait_us(5000500, 5000));          /* hold ended */
    TEST_ASSERT_EQUAL_UINT32(0, pace_hold_wait_us(5000000, 5000));          /* ends exactly now */
    TEST_ASSERT_EQUAL_UINT32(45000, pace_hold_wait_us(5000000, 5045));
    TEST_ASSERT_EQUAL_UINT32(44500, pace_hold_wait_us(5000500, 5045));      /* sub-millisecond part counted */
    TEST_ASSERT_EQUAL_UINT32(0, pace_hold_wait_us(5000000, 0));             /* never held */
}

void test_hold_wait_survives_ms_wrap(void)
{
    /* now_ms 0xFFFFFFF0 + 100 wraps; the deadline is 0x00000054 */
    int64_t now_us = (int64_t)0xFFFFFFF0ull * 1000;
    TEST_ASSERT_EQUAL_UINT32(100000, pace_hold_wait_us(now_us, 0xFFFFFFF0u + 100u));
}

void test_max_wait(void)
{
    TEST_ASSERT_EQUAL_UINT32(5, pace_max_wait_us(5, 3));
    TEST_ASSERT_EQUAL_UINT32(5, pace_max_wait_us(3, 5));
    TEST_ASSERT_EQUAL_UINT32(0, pace_max_wait_us(0, 0));
}

/* ---- back-off of the gap ---- */

void test_gap_doubles_after_refusal_up_to_the_ceiling(void)
{
    TEST_ASSERT_EQUAL_UINT32(16, pace_gap_after_refusal(8, 100));
    TEST_ASSERT_EQUAL_UINT32(32, pace_gap_after_refusal(16, 100));
    TEST_ASSERT_EQUAL_UINT32(64, pace_gap_after_refusal(32, 100));
    TEST_ASSERT_EQUAL_UINT32(100, pace_gap_after_refusal(64, 100));
    TEST_ASSERT_EQUAL_UINT32(100, pace_gap_after_refusal(100, 100));
    TEST_ASSERT_EQUAL_UINT32(100, pace_gap_after_refusal(150, 100));
}

void test_gap_halves_after_good_streak_down_to_the_floor(void)
{
    TEST_ASSERT_EQUAL_UINT32(50, pace_gap_after_good_streak(100, 8));
    TEST_ASSERT_EQUAL_UINT32(16, pace_gap_after_good_streak(32, 8));
    TEST_ASSERT_EQUAL_UINT32(8, pace_gap_after_good_streak(16, 8));
    TEST_ASSERT_EQUAL_UINT32(8, pace_gap_after_good_streak(10, 8)); /* 5 < floor */
    TEST_ASSERT_EQUAL_UINT32(12, pace_gap_after_good_streak(20, 12));
}

/* ---- congestion back-off state machine (config.h: window 200 ms, recovery 400 ms) ---- */

#define WINDOW_MS 200
#define RECOVER_MS 400
#define MAXGAP_MS 100
#define MS(x) ((uint32_t)(x) * 1000u)

void test_backoff_first_refusal_doubles_once(void)
{
    pace_backoff_t b;
    pace_backoff_reset(&b, 8);
    TEST_ASSERT_EQUAL_UINT32(8, b.gap_ms);
    TEST_ASSERT_TRUE(pace_backoff_on_refusal(&b, MS(1000) - 500, MS(1000), MAXGAP_MS, WINDOW_MS));
    TEST_ASSERT_EQUAL_UINT32(16, b.gap_ms);
}

void test_backoff_150ms_congestion_burst_doubles_at_most_once(void)
{
    /* The stack refuses everything for 150 ms. Sends are tried as often as the current gap and the
     * 45 ms hold allow; model the worst case, one attempt every 8 ms regardless, each reported 1 ms
     * after the call. */
    pace_backoff_t b;
    pace_backoff_reset(&b, 8);
    int doublings = 0;
    uint32_t t0 = MS(5000);
    for (uint32_t t = 0; t < MS(150); t += MS(8)) {
        if (pace_backoff_on_refusal(&b, t0 + t, t0 + t + 1000, MAXGAP_MS, WINDOW_MS)) {
            doublings++;
        }
    }
    TEST_ASSERT_EQUAL_INT(1, doublings);
    TEST_ASSERT_EQUAL_UINT32(16, b.gap_ms);
}

void test_backoff_150ms_burst_with_the_45ms_hold_doubles_once(void)
{
    pace_backoff_t b;
    pace_backoff_reset(&b, 8);
    int doublings = 0;
    uint32_t t0 = MS(5000);
    for (uint32_t t = 0; t <= MS(150); t += MS(45)) { /* refused at 0, 45, 90, 135 ms */
        if (pace_backoff_on_refusal(&b, t0 + t, t0 + t + 500, MAXGAP_MS, WINDOW_MS)) {
            doublings++;
        }
    }
    TEST_ASSERT_EQUAL_INT(1, doublings);
    TEST_ASSERT_EQUAL_UINT32(16, b.gap_ms);
}

void test_backoff_refusal_of_a_send_made_before_the_doubling_is_ignored(void)
{
    pace_backoff_t b;
    pace_backoff_reset(&b, 8);
    uint32_t t = MS(1000);
    TEST_ASSERT_TRUE(pace_backoff_on_refusal(&b, t, t + 100, MAXGAP_MS, WINDOW_MS)); /* doubles at t+100 */
    /* well past the window, but the send was made before the doubling (an old, slow event) */
    TEST_ASSERT_FALSE(pace_backoff_on_refusal(&b, t + 50, t + 100 + MS(300), MAXGAP_MS, WINDOW_MS));
    TEST_ASSERT_EQUAL_UINT32(16, b.gap_ms);
    /* a send made after it and reported after the window does count */
    TEST_ASSERT_TRUE(pace_backoff_on_refusal(&b, t + 100 + MS(250), t + 100 + MS(251), MAXGAP_MS, WINDOW_MS));
    TEST_ASSERT_EQUAL_UINT32(32, b.gap_ms);
}

void test_backoff_refusal_inside_the_window_is_ignored_even_for_a_later_send(void)
{
    pace_backoff_t b;
    pace_backoff_reset(&b, 8);
    uint32_t t = MS(1000);
    TEST_ASSERT_TRUE(pace_backoff_on_refusal(&b, t, t + 100, MAXGAP_MS, WINDOW_MS));
    TEST_ASSERT_FALSE(pace_backoff_on_refusal(&b, t + MS(60), t + MS(61), MAXGAP_MS, WINDOW_MS));
    TEST_ASSERT_FALSE(pace_backoff_on_refusal(&b, t + MS(150), t + MS(199), MAXGAP_MS, WINDOW_MS));
    TEST_ASSERT_EQUAL_UINT32(16, b.gap_ms);
}

void test_backoff_lasting_congestion_still_backs_off_further_up_to_the_ceiling(void)
{
    pace_backoff_t b;
    pace_backoff_reset(&b, 8);
    uint32_t t0 = MS(10000);
    uint32_t last_gap = 8;
    for (uint32_t t = 0; t < MS(3000); t += MS(45)) { /* refused for 3 s */
        pace_backoff_on_refusal(&b, t0 + t, t0 + t + 500, MAXGAP_MS, WINDOW_MS);
        TEST_ASSERT_TRUE(b.gap_ms >= last_gap);
        last_gap = b.gap_ms;
    }
    TEST_ASSERT_EQUAL_UINT32(MAXGAP_MS, b.gap_ms);
}

void test_backoff_recovers_by_time_within_a_second_after_a_150ms_burst(void)
{
    pace_backoff_t b;
    pace_backoff_reset(&b, 8);
    uint32_t t0 = MS(5000);
    uint32_t last_refusal = t0;
    for (uint32_t t = 0; t < MS(150); t += MS(8)) {
        pace_backoff_on_refusal(&b, t0 + t, t0 + t + 1000, MAXGAP_MS, WINDOW_MS);
        last_refusal = t0 + t + 1000;
    }
    TEST_ASSERT_EQUAL_UINT32(16, b.gap_ms);
    /* the send task looks every few ms; find when the gap is back */
    uint32_t back_at = 0;
    for (uint32_t t = last_refusal; t < last_refusal + MS(2000); t += MS(5)) {
        pace_backoff_recover(&b, t, 8, RECOVER_MS);
        if (b.gap_ms == 8) {
            back_at = t - last_refusal;
            break;
        }
    }
    TEST_ASSERT_TRUE(back_at >= MS(400));  /* not before the quiet time */
    TEST_ASSERT_TRUE(back_at <= MS(1000)); /* well within a second (it is ~400 ms) */
}

void test_backoff_recovery_halves_step_by_step_and_stops_at_the_floor(void)
{
    pace_backoff_t b;
    pace_backoff_reset(&b, 8);
    uint32_t t = MS(2000);
    b.gap_ms = 64;
    b.has_doubling = true;
    b.doubled_at_us = t;
    b.has_quiet = true;
    b.quiet_from_us = t;
    TEST_ASSERT_FALSE(pace_backoff_recover(&b, t + MS(399), 8, RECOVER_MS));
    TEST_ASSERT_EQUAL_UINT32(64, b.gap_ms);
    TEST_ASSERT_TRUE(pace_backoff_recover(&b, t + MS(400), 8, RECOVER_MS));
    TEST_ASSERT_EQUAL_UINT32(32, b.gap_ms);
    TEST_ASSERT_FALSE(pace_backoff_recover(&b, t + MS(799), 8, RECOVER_MS)); /* next step needs its own quiet spell */
    TEST_ASSERT_TRUE(pace_backoff_recover(&b, t + MS(800), 8, RECOVER_MS));
    TEST_ASSERT_EQUAL_UINT32(16, b.gap_ms);
    TEST_ASSERT_TRUE(pace_backoff_recover(&b, t + MS(1200), 8, RECOVER_MS));
    TEST_ASSERT_EQUAL_UINT32(8, b.gap_ms);
    TEST_ASSERT_FALSE(pace_backoff_recover(&b, t + MS(5000), 8, RECOVER_MS)); /* at the floor: nothing to do */
    TEST_ASSERT_EQUAL_UINT32(8, b.gap_ms);
}

void test_backoff_every_refusal_restarts_the_quiet_timer(void)
{
    pace_backoff_t b;
    pace_backoff_reset(&b, 8);
    uint32_t t = MS(1000);
    pace_backoff_on_refusal(&b, t, t, MAXGAP_MS, WINDOW_MS);
    TEST_ASSERT_EQUAL_UINT32(16, b.gap_ms);
    /* an ignored refusal 150 ms later still counts as "not quiet" */
    TEST_ASSERT_FALSE(pace_backoff_on_refusal(&b, t + MS(140), t + MS(150), MAXGAP_MS, WINDOW_MS));
    TEST_ASSERT_FALSE(pace_backoff_recover(&b, t + MS(150) + MS(399), 8, RECOVER_MS));
    TEST_ASSERT_EQUAL_UINT32(16, b.gap_ms);
    TEST_ASSERT_TRUE(pace_backoff_recover(&b, t + MS(150) + MS(400), 8, RECOVER_MS));
    TEST_ASSERT_EQUAL_UINT32(8, b.gap_ms);
}

void test_backoff_follows_a_raised_floor_and_resets(void)
{
    pace_backoff_t b;
    pace_backoff_reset(&b, 8);
    pace_backoff_on_refusal(&b, MS(1), MS(1), MAXGAP_MS, WINDOW_MS);
    TEST_ASSERT_EQUAL_UINT32(16, b.gap_ms);
    pace_backoff_reset(&b, 12); /* CONFIG key 0x01 changed the configured gap */
    TEST_ASSERT_EQUAL_UINT32(12, b.gap_ms);
    TEST_ASSERT_TRUE(pace_backoff_on_refusal(&b, MS(2), MS(2), MAXGAP_MS, WINDOW_MS)); /* no stale window */
    TEST_ASSERT_EQUAL_UINT32(24, b.gap_ms);
    /* recovery never goes below the floor: 24 -> 12, not 12 or below */
    TEST_ASSERT_TRUE(pace_backoff_recover(&b, MS(2) + MS(400), 12, RECOVER_MS));
    TEST_ASSERT_EQUAL_UINT32(12, b.gap_ms);
}

void test_backoff_survives_clock_wrap(void)
{
    pace_backoff_t b;
    pace_backoff_reset(&b, 8);
    uint32_t t = 0u - MS(50); /* 50 ms before the 32-bit us clock wraps */
    TEST_ASSERT_TRUE(pace_backoff_on_refusal(&b, t, t, MAXGAP_MS, WINDOW_MS));
    TEST_ASSERT_FALSE(pace_backoff_on_refusal(&b, t + MS(60), t + MS(100), MAXGAP_MS, WINDOW_MS)); /* after the wrap, in window */
    TEST_ASSERT_EQUAL_UINT32(16, b.gap_ms);
    TEST_ASSERT_FALSE(pace_backoff_recover(&b, t + MS(100) + MS(399), 8, RECOVER_MS));
    TEST_ASSERT_TRUE(pace_backoff_recover(&b, t + MS(100) + MS(400), 8, RECOVER_MS));
    TEST_ASSERT_EQUAL_UINT32(8, b.gap_ms);
}

int main(void)
{
    UNITY_BEGIN();
    RUN_TEST(test_gap_wait_counts_down_to_zero);
    RUN_TEST(test_gap_wait_nothing_sent_yet_goes_now);
    RUN_TEST(test_gap_wait_survives_clock_wrap);
    RUN_TEST(test_gap_wait_last_send_ahead_of_now_does_not_block);
    RUN_TEST(test_gap_wait_follows_the_configured_gap);
    RUN_TEST(test_arrival_pending_frame_goes_when_gap_ends);
    RUN_TEST(test_arrival_keepalive_waits_longer_than_the_gap);
    RUN_TEST(test_arrival_keepalive_never_sooner_than_the_gap);
    RUN_TEST(test_arrival_first_send_after_connect_is_immediate);
    RUN_TEST(test_simulation_250hz_gap8_sends_every_8ms_and_waits_at_most_one_input_period);
    RUN_TEST(test_simulation_gap_below_the_input_period_sends_every_frame_on_arrival);
    RUN_TEST(test_simulation_quiet_pad_gets_keepalives_at_15ms);
    RUN_TEST(test_period_update_converges_and_ignores_outliers);
    RUN_TEST(test_align_waits_for_the_next_input_when_the_frame_is_half_a_period_old);
    RUN_TEST(test_align_sends_a_fresh_frame_at_once);
    RUN_TEST(test_align_does_not_wait_when_the_next_input_is_too_far);
    RUN_TEST(test_align_unknown_period_or_zero_max_defer_never_waits);
    RUN_TEST(test_align_overdue_input_sends_the_pending_frame);
    RUN_TEST(test_align_deadline_is_fixed_per_frame_and_a_new_frame_resets_it);
    RUN_TEST(test_align_survives_clock_wrap);
    RUN_TEST(test_align_min_age_sets_the_trigger);
    RUN_TEST(test_simulation_without_alignment_keeps_the_phase_lock);
    RUN_TEST(test_simulation_the_first_proposal_leaves_a_sawtooth_of_about_a_millisecond);
    RUN_TEST(test_simulation_alignment_keeps_the_carried_age_under_half_a_ms);
    RUN_TEST(test_simulation_alignment_is_independent_of_the_starting_phase);
    RUN_TEST(test_simulation_alignment_without_jitter_sits_at_the_latency);
    RUN_TEST(test_simulation_alignment_with_other_gaps_never_breaks_the_gap);
    RUN_TEST(test_simulation_alignment_quiet_pad_still_gets_the_keepalive_pace);
    RUN_TEST(test_tick_due_and_wait);
    RUN_TEST(test_tick_advance_keeps_the_grid_unless_late);
    RUN_TEST(test_tick_survives_clock_wrap);
    RUN_TEST(test_hold_wait);
    RUN_TEST(test_hold_wait_survives_ms_wrap);
    RUN_TEST(test_max_wait);
    RUN_TEST(test_gap_doubles_after_refusal_up_to_the_ceiling);
    RUN_TEST(test_gap_halves_after_good_streak_down_to_the_floor);
    RUN_TEST(test_backoff_first_refusal_doubles_once);
    RUN_TEST(test_backoff_150ms_congestion_burst_doubles_at_most_once);
    RUN_TEST(test_backoff_150ms_burst_with_the_45ms_hold_doubles_once);
    RUN_TEST(test_backoff_refusal_of_a_send_made_before_the_doubling_is_ignored);
    RUN_TEST(test_backoff_refusal_inside_the_window_is_ignored_even_for_a_later_send);
    RUN_TEST(test_backoff_lasting_congestion_still_backs_off_further_up_to_the_ceiling);
    RUN_TEST(test_backoff_recovers_by_time_within_a_second_after_a_150ms_burst);
    RUN_TEST(test_backoff_recovery_halves_step_by_step_and_stops_at_the_floor);
    RUN_TEST(test_backoff_every_refusal_restarts_the_quiet_timer);
    RUN_TEST(test_backoff_follows_a_raised_floor_and_resets);
    RUN_TEST(test_backoff_survives_clock_wrap);
    return UNITY_END();
}
