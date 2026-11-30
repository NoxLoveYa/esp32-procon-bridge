#include <stdint.h>
#include <string.h>
#include <unity.h>

#include "bridge_stats.h"
#include "frame_parser.h"
#include "protocol.h"

static bridge_stats_t s;
static stats_context_t ctx;
static uint8_t out[STATS_PAYLOAD_LEN];

void setUp(void)
{
    stats_reset(&s);
    ctx.sniff_interval = 0;
    ctx.min_gap_ms = 8;
    ctx.send_mode = 1;
    ctx.gyro_mode = 2;
    ctx.allow_sniff = 1;
    ctx.effective_gap_ms = 8;
    memset(out, 0xEE, sizeof(out));
}

void tearDown(void) {}

static uint16_t field(int i)
{
    return (uint16_t)(out[i * 2] | (out[i * 2 + 1] << 8));
}

void test_payload_length_matches_protocol(void)
{
    TEST_ASSERT_EQUAL(PROTO_STATS_LEN, STATS_PAYLOAD_LEN);
    TEST_ASSERT_EQUAL(26, STATS_PAYLOAD_LEN);
}

void test_empty_second_packs_zero_counters_and_the_context(void)
{
    stats_pack(&s, &ctx, out);
    for (int i = 0; i < 7; i++) {
        TEST_ASSERT_EQUAL_UINT16(0, field(i)); /* counters, waits, send-complete: no division by zero */
    }
    TEST_ASSERT_EQUAL_UINT16(0, field(7));  /* sniff interval: active mode */
    TEST_ASSERT_EQUAL_UINT16(8, field(8));  /* min gap */
    TEST_ASSERT_EQUAL_UINT16(1, field(9));  /* send mode */
    TEST_ASSERT_EQUAL_UINT16(2, field(10)); /* gyro scaling */
    TEST_ASSERT_EQUAL_UINT16(1, field(11)); /* allow sniff */
    TEST_ASSERT_EQUAL_UINT16(8, field(12)); /* effective gap: no back-off, equals the min gap */
}

void test_every_field_lands_at_its_offset_little_endian(void)
{
    for (int i = 0; i < 125; i++) {
        stats_on_accepted(&s);
    }
    for (int i = 0; i < 3; i++) {
        stats_on_refused(&s);
    }
    for (int i = 0; i < 250; i++) {
        stats_on_input(&s);
    }
    stats_on_wait(&s, 2000);
    stats_on_wait(&s, 4000);
    stats_on_wait(&s, 600);   /* avg 2200, max 4000 */
    stats_on_done(&s, 1000);
    stats_on_done(&s, 3000);  /* avg 2000, max 3000 */
    ctx.sniff_interval = 0x0123;
    ctx.min_gap_ms = 0x0C;
    ctx.send_mode = 0;
    ctx.gyro_mode = 1;
    ctx.allow_sniff = 0;
    ctx.effective_gap_ms = 0x0140; /* 320: both bytes of the new field are used */
    stats_pack(&s, &ctx, out);

    TEST_ASSERT_EQUAL_HEX8(125, out[0]);   /* offset 0: accepted */
    TEST_ASSERT_EQUAL_HEX8(0, out[1]);
    TEST_ASSERT_EQUAL_UINT16(125, field(0));
    TEST_ASSERT_EQUAL_UINT16(3, field(1));     /* offset 2: refused */
    TEST_ASSERT_EQUAL_UINT16(250, field(2));   /* offset 4: INPUT frames */
    TEST_ASSERT_EQUAL_UINT16(2200, field(3));  /* offset 6: average wait */
    TEST_ASSERT_EQUAL_UINT16(4000, field(4));  /* offset 8: max wait */
    TEST_ASSERT_EQUAL_UINT16(2000, field(5));  /* offset 10: average send-complete */
    TEST_ASSERT_EQUAL_UINT16(3000, field(6));  /* offset 12: max send-complete */
    TEST_ASSERT_EQUAL_HEX8(0x23, out[14]);     /* offset 14: sniff interval, low byte first */
    TEST_ASSERT_EQUAL_HEX8(0x01, out[15]);
    TEST_ASSERT_EQUAL_UINT16(0x0C, field(8));  /* offset 16: min gap */
    TEST_ASSERT_EQUAL_UINT16(0, field(9));     /* offset 18: send mode */
    TEST_ASSERT_EQUAL_UINT16(1, field(10));    /* offset 20: gyro scaling */
    TEST_ASSERT_EQUAL_UINT16(0, field(11));    /* offset 22: allow sniff */
    TEST_ASSERT_EQUAL_HEX8(0x40, out[24]);     /* offset 24: effective gap, low byte first */
    TEST_ASSERT_EQUAL_HEX8(0x01, out[25]);
    TEST_ASSERT_EQUAL_UINT16(0x0140, field(12));
}

void test_average_rounds_down_and_uses_64_bit_sums(void)
{
    /* 7 + 8 = 15 / 2 = 7 */
    stats_on_wait(&s, 7);
    stats_on_wait(&s, 8);
    stats_pack(&s, &ctx, out);
    TEST_ASSERT_EQUAL_UINT16(7, field(3));

    /* sums beyond 32 bits: 3 samples of 3 s each */
    stats_reset(&s);
    for (int i = 0; i < 3; i++) {
        stats_on_done(&s, 3000000u);
    }
    s.done_sum_us += 4000000000ull; /* push the sum above 2^32 */
    s.done_n += 1;                  /* 4 samples: (9e6 + 4e9) / 4 = 1002250000 -> saturates at 65535 */
    stats_pack(&s, &ctx, out);
    TEST_ASSERT_EQUAL_UINT16(0xFFFF, field(5));
}

void test_fields_saturate_at_u16(void)
{
    s.accepted = 70000;
    s.refused = 65536;
    s.inputs = 65535;
    stats_on_wait(&s, 5000000u);
    stats_on_done(&s, 70000u);
    stats_pack(&s, &ctx, out);
    TEST_ASSERT_EQUAL_UINT16(0xFFFF, field(0));
    TEST_ASSERT_EQUAL_UINT16(0xFFFF, field(1));
    TEST_ASSERT_EQUAL_UINT16(65535, field(2));
    TEST_ASSERT_EQUAL_UINT16(0xFFFF, field(3));
    TEST_ASSERT_EQUAL_UINT16(0xFFFF, field(4));
    TEST_ASSERT_EQUAL_UINT16(0xFFFF, field(5));
    TEST_ASSERT_EQUAL_UINT16(0xFFFF, field(6));
}

void test_max_keeps_the_largest_and_pack_does_not_reset(void)
{
    stats_on_wait(&s, 100);
    stats_on_wait(&s, 900);
    stats_on_wait(&s, 300);
    stats_pack(&s, &ctx, out);
    TEST_ASSERT_EQUAL_UINT16(900, field(4));
    stats_pack(&s, &ctx, out); /* the caller resets: packing twice gives the same */
    TEST_ASSERT_EQUAL_UINT16(900, field(4));
    TEST_ASSERT_EQUAL_UINT16(433, field(3)); /* 1300 / 3 */
    stats_reset(&s);
    stats_pack(&s, &ctx, out);
    TEST_ASSERT_EQUAL_UINT16(0, field(3));
    TEST_ASSERT_EQUAL_UINT16(0, field(4));
}

/* ---- send-call queue: send-complete events come back in call order ---- */

void test_txq_pairs_events_with_calls_in_order(void)
{
    txq_t q;
    txq_reset(&q);
    uint32_t t;
    bool stream;
    TEST_ASSERT_FALSE(txq_pop(&q, &t, &stream));
    txq_push(&q, 1000, true);
    txq_push(&q, 9000, false); /* a 0x21 subcommand reply in between */
    txq_push(&q, 17000, true);
    TEST_ASSERT_TRUE(txq_pop(&q, &t, &stream));
    TEST_ASSERT_EQUAL_UINT32(1000, t);
    TEST_ASSERT_TRUE(stream);
    TEST_ASSERT_TRUE(txq_pop(&q, &t, &stream));
    TEST_ASSERT_EQUAL_UINT32(9000, t);
    TEST_ASSERT_FALSE(stream);
    TEST_ASSERT_TRUE(txq_pop(&q, &t, &stream));
    TEST_ASSERT_EQUAL_UINT32(17000, t);
    TEST_ASSERT_FALSE(txq_pop(&q, &t, &stream));
}

void test_txq_unpush_takes_back_the_newest_only(void)
{
    txq_t q;
    txq_reset(&q);
    txq_push(&q, 1, true);
    txq_push(&q, 2, true);
    TEST_ASSERT_TRUE(txq_unpush(&q)); /* the call that failed */
    uint32_t t;
    bool stream;
    TEST_ASSERT_TRUE(txq_pop(&q, &t, &stream));
    TEST_ASSERT_EQUAL_UINT32(1, t);
    TEST_ASSERT_FALSE(txq_pop(&q, &t, &stream));
    TEST_ASSERT_FALSE(txq_unpush(&q));
}

void test_txq_full_drops_the_oldest(void)
{
    txq_t q;
    txq_reset(&q);
    for (uint32_t i = 1; i <= TXQ_CAP + 3; i++) {
        txq_push(&q, i, true);
    }
    uint32_t t;
    bool stream;
    TEST_ASSERT_TRUE(txq_pop(&q, &t, &stream));
    TEST_ASSERT_EQUAL_UINT32(4, t); /* 1..3 were dropped */
    for (uint32_t i = 5; i <= TXQ_CAP + 3; i++) {
        TEST_ASSERT_TRUE(txq_pop(&q, &t, &stream));
        TEST_ASSERT_EQUAL_UINT32(i, t);
    }
    TEST_ASSERT_FALSE(txq_pop(&q, &t, &stream));
}

void test_txq_wraps_around_the_ring(void)
{
    txq_t q;
    txq_reset(&q);
    uint32_t t;
    bool stream;
    for (uint32_t i = 0; i < 100; i++) { /* push/pop through the ring several times */
        txq_push(&q, i, (i & 1) != 0);
        TEST_ASSERT_TRUE(txq_pop(&q, &t, &stream));
        TEST_ASSERT_EQUAL_UINT32(i, t);
        TEST_ASSERT_EQUAL((i & 1) != 0, stream);
    }
}

/* ---- the frame carrying it ---- */

static int frames;
static uint8_t last_type;
static uint8_t last_len;

static void on_frame(uint8_t type, const uint8_t *payload, uint8_t len, void *user)
{
    (void)payload;
    (void)user;
    last_type = type;
    last_len = len;
    frames++;
}

void test_stats_frame_encoding(void)
{
    stats_pack(&s, &ctx, out);
    uint8_t f[FRAME_MAX_LEN];
    size_t n = frame_encode(PROTO_TYPE_STATS, out, STATS_PAYLOAD_LEN, f);
    TEST_ASSERT_EQUAL(4 + 26 + 1, n);
    TEST_ASSERT_EQUAL_HEX8(0xA5, f[0]);
    TEST_ASSERT_EQUAL_HEX8(0x5A, f[1]);
    TEST_ASSERT_EQUAL_HEX8(0x23, f[2]);
    TEST_ASSERT_EQUAL_HEX8(26, f[3]);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(out, &f[4], 26);
}

/* ---- PING / CONFIG frames reach the callback (the firmware's side of PROTOCOL.md) ---- */

void test_parser_accepts_ping_and_config_with_exact_lengths(void)
{
    frame_parser_t p;
    frame_parser_init(&p, on_frame, NULL);
    frames = 0;
    uint8_t f[FRAME_MAX_LEN];
    uint8_t token[PROTO_PING_LEN] = {1, 2, 3, 4};
    size_t n = frame_encode(PROTO_TYPE_PING, token, sizeof(token), f);
    frame_parser_feed(&p, f, n, 0);
    TEST_ASSERT_EQUAL(1, frames);
    TEST_ASSERT_EQUAL_HEX8(PROTO_TYPE_PING, last_type);
    TEST_ASSERT_EQUAL(4, last_len);

    const uint8_t cfg[PROTO_CONFIG_LEN] = {PROTO_CFG_MIN_GAP, 12, 0};
    n = frame_encode(PROTO_TYPE_CONFIG, cfg, sizeof(cfg), f);
    frame_parser_feed(&p, f, n, 0);
    TEST_ASSERT_EQUAL(2, frames);
    TEST_ASSERT_EQUAL_HEX8(PROTO_TYPE_CONFIG, last_type);
    TEST_ASSERT_EQUAL(3, last_len);

    /* wrong lengths are dropped */
    n = frame_encode(PROTO_TYPE_PING, token, 3, f);
    frame_parser_feed(&p, f, n, 0);
    n = frame_encode(PROTO_TYPE_CONFIG, cfg, 2, f);
    frame_parser_feed(&p, f, n, 0);
    TEST_ASSERT_EQUAL(2, frames);
}

void test_parser_still_rejects_esp_to_pc_types(void)
{
    frame_parser_t p;
    frame_parser_init(&p, on_frame, NULL);
    frames = 0;
    uint8_t f[FRAME_MAX_LEN];
    uint8_t pong[PROTO_PONG_LEN] = {0};
    frame_parser_feed(&p, f, frame_encode(PROTO_TYPE_PONG, pong, sizeof(pong), f), 0);
    uint8_t stats[PROTO_STATS_LEN] = {0};
    frame_parser_feed(&p, f, frame_encode(PROTO_TYPE_STATS, stats, sizeof(stats), f), 0);
    TEST_ASSERT_EQUAL(0, frames);
}

int main(void)
{
    UNITY_BEGIN();
    RUN_TEST(test_payload_length_matches_protocol);
    RUN_TEST(test_empty_second_packs_zero_counters_and_the_context);
    RUN_TEST(test_every_field_lands_at_its_offset_little_endian);
    RUN_TEST(test_average_rounds_down_and_uses_64_bit_sums);
    RUN_TEST(test_fields_saturate_at_u16);
    RUN_TEST(test_max_keeps_the_largest_and_pack_does_not_reset);
    RUN_TEST(test_txq_pairs_events_with_calls_in_order);
    RUN_TEST(test_txq_unpush_takes_back_the_newest_only);
    RUN_TEST(test_txq_full_drops_the_oldest);
    RUN_TEST(test_txq_wraps_around_the_ring);
    RUN_TEST(test_stats_frame_encoding);
    RUN_TEST(test_parser_accepts_ping_and_config_with_exact_lengths);
    RUN_TEST(test_parser_still_rejects_esp_to_pc_types);
    return UNITY_END();
}
