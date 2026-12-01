#include <stdint.h>
#include <unity.h>

#include "link_watch.h"

#define REPAIR 1500
#define DISCONNECT 3500
#define RESTART 7000

void setUp(void) {}
void tearDown(void) {}

static link_watch_action_t poll(link_watch_t *w, uint32_t now, bool linked, uint32_t accepted)
{
    return link_watch_poll(w, now, linked, accepted, REPAIR, DISCONNECT, RESTART);
}

void test_a_working_stream_keeps_the_watchdog_quiet(void)
{
    link_watch_t w;
    link_watch_reset(&w, 1000, 0);
    uint32_t accepted = 0;
    for (uint32_t t = 1000; t < 120000; t += 200) {
        accepted += 13; /* 65 reports a second */
        TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, t, true, accepted));
    }
}

void test_the_handshake_pace_is_healthy(void)
{
    link_watch_t w;
    link_watch_reset(&w, 0, 0);
    uint32_t accepted = 0;
    for (uint32_t t = 0; t < 60000; t += 200) {
        accepted += 3; /* 66 ms between reports: 15 a second */
        TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, t, true, accepted));
    }
}

void test_no_progress_escalates_through_the_stages_once_each(void)
{
    link_watch_t w;
    link_watch_reset(&w, 1000, 5);
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, 1000 + REPAIR - 1, true, 5));
    TEST_ASSERT_EQUAL(LINK_WATCH_REPAIR, poll(&w, 1000 + REPAIR, true, 5));
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, 1000 + REPAIR + 200, true, 5)); /* not again */
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, 1000 + DISCONNECT - 1, true, 5));
    TEST_ASSERT_EQUAL(LINK_WATCH_DISCONNECT, poll(&w, 1000 + DISCONNECT, true, 5));
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, 1000 + DISCONNECT + 200, true, 5));
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, 1000 + RESTART - 1, true, 5));
    TEST_ASSERT_EQUAL(LINK_WATCH_RESTART, poll(&w, 1000 + RESTART, true, 5));
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, 1000 + RESTART + 5000, true, 5));
}

void test_a_trickle_is_not_progress(void)
{
    /* the link lets about 5 reports a second through (a repair that does not last): still stuck */
    link_watch_t w;
    link_watch_reset(&w, 0, 0);
    uint32_t accepted = 0;
    bool repaired = false, dropped = false, restarted = false;
    for (uint32_t t = 200; t <= RESTART; t += 200) {
        accepted += 1;
        link_watch_action_t a = poll(&w, t, true, accepted);
        repaired |= a == LINK_WATCH_REPAIR;
        dropped |= a == LINK_WATCH_DISCONNECT;
        restarted |= a == LINK_WATCH_RESTART;
    }
    TEST_ASSERT_TRUE(repaired);
    TEST_ASSERT_TRUE(dropped);
    TEST_ASSERT_TRUE(restarted);
}

void test_a_late_poll_skips_to_the_stage_that_is_due(void)
{
    link_watch_t w;
    link_watch_reset(&w, 0, 0);
    TEST_ASSERT_EQUAL(LINK_WATCH_DISCONNECT, poll(&w, 4000, true, 0)); /* repair time passed unseen */
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, 4200, true, 0));       /* repair is not run late */
    TEST_ASSERT_EQUAL(LINK_WATCH_RESTART, poll(&w, 9000, true, 0));
}

void test_repair_that_works_ends_the_spell(void)
{
    link_watch_t w;
    link_watch_reset(&w, 0, 0);
    TEST_ASSERT_EQUAL(LINK_WATCH_REPAIR, poll(&w, REPAIR, true, 0));
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, REPAIR + 200, true, 40)); /* reports flow again ... */
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, REPAIR + 400, true, 53)); /* ... a full window is healthy */
    /* a new stall counts from the healthy poll, with all stages available again */
    uint32_t t0 = REPAIR + 400;
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, t0 + REPAIR - 1, true, 53));
    TEST_ASSERT_EQUAL(LINK_WATCH_REPAIR, poll(&w, t0 + REPAIR, true, 53));
}

void test_not_linked_sleeps_and_restarts_the_spell(void)
{
    link_watch_t w;
    link_watch_reset(&w, 0, 0);
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, 10000, false, 0)); /* link down: nothing, however long */
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, 10200, true, 0));  /* linked again: new spell starts here */
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, 10200 + REPAIR - 1, true, 0));
    TEST_ASSERT_EQUAL(LINK_WATCH_REPAIR, poll(&w, 10200 + REPAIR, true, 0));
}

void test_works_across_the_clock_wrap(void)
{
    link_watch_t w;
    uint32_t start = 0xFFFFFFFFu - 500u;
    link_watch_reset(&w, start, 0);
    TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, start + 1000, true, 0)); /* wrapped, 1000 ms elapsed */
    TEST_ASSERT_EQUAL(LINK_WATCH_REPAIR, poll(&w, start + REPAIR, true, 0));
}

void test_accepted_counter_wrap_is_harmless(void)
{
    link_watch_t w;
    uint32_t accepted = 0xFFFFFFF0u;
    link_watch_reset(&w, 0, accepted);
    for (uint32_t t = 200; t < 20000; t += 200) {
        accepted += 13;
        TEST_ASSERT_EQUAL(LINK_WATCH_NONE, poll(&w, t, true, accepted));
    }
}

void test_handshake_pauses_are_shorter_than_the_repair_time(void)
{
    /* first report delay 100 ms + sniff pause 250 ms + back-off 45 ms must stay under the first stage */
    TEST_ASSERT_TRUE(100 + 250 + 45 < REPAIR);
}

int main(void)
{
    UNITY_BEGIN();
    RUN_TEST(test_a_working_stream_keeps_the_watchdog_quiet);
    RUN_TEST(test_the_handshake_pace_is_healthy);
    RUN_TEST(test_no_progress_escalates_through_the_stages_once_each);
    RUN_TEST(test_a_trickle_is_not_progress);
    RUN_TEST(test_a_late_poll_skips_to_the_stage_that_is_due);
    RUN_TEST(test_repair_that_works_ends_the_spell);
    RUN_TEST(test_not_linked_sleeps_and_restarts_the_spell);
    RUN_TEST(test_works_across_the_clock_wrap);
    RUN_TEST(test_accepted_counter_wrap_is_harmless);
    RUN_TEST(test_handshake_pauses_are_shorter_than_the_repair_time);
    return UNITY_END();
}
