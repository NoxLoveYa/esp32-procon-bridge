#include <stdint.h>
#include <string.h>
#include <unity.h>

#include "crc8.h"
#include "frame_parser.h"
#include "protocol.h"

typedef struct {
    int count;
    uint8_t type[64];
    uint8_t len[64];
    uint8_t payload[64][FRAME_MAX_PAYLOAD];
} sink_t;

static sink_t sink;
static frame_parser_t parser;

static void on_frame(uint8_t type, const uint8_t *payload, uint8_t len, void *user)
{
    sink_t *s = user;
    if (s->count < 64) {
        s->type[s->count] = type;
        s->len[s->count] = len;
        memcpy(s->payload[s->count], payload, len);
    }
    s->count++;
}

void setUp(void)
{
    memset(&sink, 0, sizeof(sink));
    frame_parser_init(&parser, on_frame, &sink);
}

void tearDown(void) {}

static size_t make_input(uint8_t seed, uint8_t *out)
{
    uint8_t payload[PROTO_INPUT_LEN];
    for (int i = 0; i < PROTO_INPUT_LEN; i++) {
        payload[i] = (uint8_t)(seed + i * 7);
    }
    return frame_encode(PROTO_TYPE_INPUT, payload, PROTO_INPUT_LEN, out);
}

static size_t make_command(uint8_t cmd, uint8_t *out)
{
    return frame_encode(PROTO_TYPE_COMMAND, &cmd, 1, out);
}

static void feed(const uint8_t *d, size_t n)
{
    frame_parser_feed(&parser, d, n, 0);
}

void test_crc8_check_value(void)
{
    /* CRC-8 (poly 0x07, init 0, no reflection, no xorout) of "123456789" is 0xF4. */
    TEST_ASSERT_EQUAL_HEX8(0xF4, crc8_update(0, (const uint8_t *)"123456789", 9));
    TEST_ASSERT_EQUAL_HEX8(0x00, crc8_update(0, (const uint8_t *)"", 0));
}

void test_encode_layout(void)
{
    uint8_t frame[FRAME_MAX_LEN];
    uint8_t payload[2] = {0xAB, 0xCD};
    size_t n = frame_encode(0x21, payload, 2, frame);
    TEST_ASSERT_EQUAL(7, n);
    TEST_ASSERT_EQUAL_HEX8(0xA5, frame[0]);
    TEST_ASSERT_EQUAL_HEX8(0x5A, frame[1]);
    TEST_ASSERT_EQUAL_HEX8(0x21, frame[2]);
    TEST_ASSERT_EQUAL_HEX8(0x02, frame[3]);
    uint8_t crc = crc8_update(0, &frame[2], 4); /* type, len, payload */
    TEST_ASSERT_EQUAL_HEX8(crc, frame[6]);
}

void test_valid_input_frame(void)
{
    uint8_t f[FRAME_MAX_LEN];
    size_t n = make_input(1, f);
    TEST_ASSERT_EQUAL(50, n);
    feed(f, n);
    TEST_ASSERT_EQUAL(1, sink.count);
    TEST_ASSERT_EQUAL_HEX8(PROTO_TYPE_INPUT, sink.type[0]);
    TEST_ASSERT_EQUAL(PROTO_INPUT_LEN, sink.len[0]);
    TEST_ASSERT_EQUAL_HEX8(1, sink.payload[0][0]);
    TEST_ASSERT_EQUAL_HEX8((uint8_t)(1 + 44 * 7), sink.payload[0][44]);
}

void test_command_frame(void)
{
    uint8_t f[FRAME_MAX_LEN];
    size_t n = make_command(PROTO_CMD_FORGET, f);
    feed(f, n);
    TEST_ASSERT_EQUAL(1, sink.count);
    TEST_ASSERT_EQUAL_HEX8(PROTO_TYPE_COMMAND, sink.type[0]);
    TEST_ASSERT_EQUAL_HEX8(PROTO_CMD_FORGET, sink.payload[0][0]);
}

void test_byte_at_a_time(void)
{
    uint8_t f[FRAME_MAX_LEN];
    size_t n = make_input(9, f);
    for (size_t i = 0; i < n; i++) {
        feed(&f[i], 1);
    }
    TEST_ASSERT_EQUAL(1, sink.count);
}

void test_back_to_back_frames(void)
{
    uint8_t f[3 * FRAME_MAX_LEN];
    size_t n = 0;
    n += make_input(1, f + n);
    n += make_command(PROTO_CMD_REQUEST_STATUS, f + n);
    n += make_input(2, f + n);
    feed(f, n);
    TEST_ASSERT_EQUAL(3, sink.count);
    TEST_ASSERT_EQUAL_HEX8(PROTO_TYPE_COMMAND, sink.type[1]);
}

void test_boot_rom_text_before_frame(void)
{
    const char *rom = "ets Jun  8 2016 00:22:57\r\n\r\nrst:0x1 (POWERON_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)\r\n";
    uint8_t f[FRAME_MAX_LEN];
    size_t n = make_input(3, f);
    feed((const uint8_t *)rom, strlen(rom));
    feed(f, n);
    TEST_ASSERT_EQUAL(1, sink.count);
    TEST_ASSERT_EQUAL(strlen(rom), parser.stats.garbage);
}

void test_garbage_between_frames(void)
{
    uint8_t f[FRAME_MAX_LEN];
    const uint8_t junk[] = {0x00, 0xFF, 0xA5, 0xA5, 0x5A, 0x5A, 0x33, 0xA5};
    size_t n = make_input(4, f);
    feed(f, n);
    feed(junk, sizeof(junk));
    n = make_input(5, f);
    feed(f, n);
    TEST_ASSERT_EQUAL(2, sink.count);
    TEST_ASSERT_EQUAL_HEX8(5, sink.payload[1][0]);
}

void test_bad_crc_dropped_then_recovers(void)
{
    uint8_t f[FRAME_MAX_LEN];
    size_t n = make_input(6, f);
    f[n - 1] ^= 0x01;
    feed(f, n);
    TEST_ASSERT_EQUAL(0, sink.count);
    TEST_ASSERT_EQUAL(1, parser.stats.bad_crc);
    n = make_input(7, f);
    feed(f, n);
    TEST_ASSERT_EQUAL(1, sink.count);
    TEST_ASSERT_EQUAL_HEX8(7, sink.payload[0][0]);
}

void test_corrupt_payload_byte_dropped(void)
{
    uint8_t f[FRAME_MAX_LEN];
    size_t n = make_input(6, f);
    f[10] ^= 0x40;
    feed(f, n);
    TEST_ASSERT_EQUAL(0, sink.count);
}

void test_real_frame_hidden_inside_false_sync(void)
{
    /* An INPUT header whose payload never comes (a lost frame), followed by real frames. The false
     * candidate swallows 46 bytes of them and fails its CRC; every real frame must still arrive. */
    uint8_t buf[FRAME_MAX_LEN + 8 * 8];
    size_t n = 0;
    buf[n++] = PROTO_SYNC0;
    buf[n++] = PROTO_SYNC1;
    buf[n++] = PROTO_TYPE_INPUT;
    buf[n++] = PROTO_INPUT_LEN;
    for (int i = 0; i < 8; i++) {
        n += make_command((uint8_t)(0x10 + i), buf + n);
    }
    feed(buf, n);
    TEST_ASSERT_EQUAL(8, sink.count);
    for (int i = 0; i < 8; i++) {
        TEST_ASSERT_EQUAL_HEX8(0x10 + i, sink.payload[i][0]);
    }
}

void test_false_sync_with_short_candidate(void)
{
    /* A5 5A 11 01 [A5] [5A] ... : a command candidate whose "payload" and "crc" eat the next sync. */
    uint8_t buf[2 * FRAME_MAX_LEN];
    size_t n = 0;
    buf[n++] = PROTO_SYNC0;
    buf[n++] = PROTO_SYNC1;
    buf[n++] = PROTO_TYPE_COMMAND;
    buf[n++] = PROTO_COMMAND_LEN;
    n += make_command(PROTO_CMD_FORGET, buf + n);
    feed(buf, n);
    TEST_ASSERT_EQUAL(1, sink.count);
    TEST_ASSERT_EQUAL_HEX8(PROTO_CMD_FORGET, sink.payload[0][0]);
}

void test_unknown_type_dropped(void)
{
    uint8_t f[FRAME_MAX_LEN];
    uint8_t payload[2] = {1, 2};
    size_t n = frame_encode(0x30, payload, 2, f);
    feed(f, n);
    TEST_ASSERT_EQUAL(0, sink.count);
    TEST_ASSERT_TRUE(parser.stats.bad_header >= 1);
    n = make_command(PROTO_CMD_REQUEST_STATUS, f);
    feed(f, n);
    TEST_ASSERT_EQUAL(1, sink.count);
}

void test_esp_to_pc_types_are_not_accepted(void)
{
    uint8_t f[FRAME_MAX_LEN];
    uint8_t rumble[PROTO_RUMBLE_LEN] = {0};
    size_t n = frame_encode(PROTO_TYPE_RUMBLE, rumble, PROTO_RUMBLE_LEN, f);
    feed(f, n);
    TEST_ASSERT_EQUAL(0, sink.count);
}

void test_wrong_length_for_type_dropped(void)
{
    uint8_t f[FRAME_MAX_LEN];
    uint8_t payload[10] = {0};
    size_t n = frame_encode(PROTO_TYPE_INPUT, payload, 10, f);
    feed(f, n);
    TEST_ASSERT_EQUAL(0, sink.count);
    n = make_input(8, f);
    feed(f, n);
    TEST_ASSERT_EQUAL(1, sink.count);
}

void test_stalled_partial_frame_is_discarded(void)
{
    uint8_t f[FRAME_MAX_LEN];
    size_t n = make_input(1, f);
    frame_parser_feed(&parser, f, 20, 1000); /* the first 20 bytes only */
    frame_parser_tick(&parser, 1000 + FRAME_STALL_MS + 1);
    TEST_ASSERT_EQUAL(1, parser.stats.stalled);
    /* A fresh whole frame now parses; without the discard the old prefix would corrupt it. */
    frame_parser_feed(&parser, f, n, 2000);
    TEST_ASSERT_EQUAL(1, sink.count);
}

void test_tick_does_not_touch_idle_or_fresh_parser(void)
{
    frame_parser_tick(&parser, 100000);
    TEST_ASSERT_EQUAL(0, parser.stats.stalled);
    uint8_t f[FRAME_MAX_LEN];
    frame_parser_feed(&parser, f, 0, 0);
    size_t n = make_input(1, f);
    frame_parser_feed(&parser, f, 10, 5000);
    frame_parser_tick(&parser, 5010);
    TEST_ASSERT_EQUAL(0, parser.stats.stalled);
    frame_parser_feed(&parser, f + 10, n - 10, 5011);
    TEST_ASSERT_EQUAL(1, sink.count);
}

static uint32_t rng_state = 12345;
static uint8_t rng(void)
{
    rng_state = rng_state * 1664525u + 1013904223u;
    return (uint8_t)(rng_state >> 24);
}

void test_fuzz_frames_survive_random_garbage(void)
{
    int sent = 0;
    for (int round = 0; round < 500; round++) {
        uint8_t junk[40];
        size_t jn = rng() % sizeof(junk);
        for (size_t i = 0; i < jn; i++) {
            junk[i] = rng();
        }
        feed(junk, jn);
        uint8_t f[FRAME_MAX_LEN];
        size_t n = make_input((uint8_t)round, f);
        feed(f, n);
        sent++;
        /* Re-feed a cleanly delimited frame so a collision with the junk cannot hide it. */
        n = make_command(PROTO_CMD_REQUEST_STATUS, f);
        feed(f, n);
        sent++;
    }
    /* Fixed seed. A junk-made false candidate is resolved by the resync replay, so none may be lost. */
    TEST_ASSERT_EQUAL(sent, sink.count);
}

int main(void)
{
    UNITY_BEGIN();
    RUN_TEST(test_crc8_check_value);
    RUN_TEST(test_encode_layout);
    RUN_TEST(test_valid_input_frame);
    RUN_TEST(test_command_frame);
    RUN_TEST(test_byte_at_a_time);
    RUN_TEST(test_back_to_back_frames);
    RUN_TEST(test_boot_rom_text_before_frame);
    RUN_TEST(test_garbage_between_frames);
    RUN_TEST(test_bad_crc_dropped_then_recovers);
    RUN_TEST(test_corrupt_payload_byte_dropped);
    RUN_TEST(test_real_frame_hidden_inside_false_sync);
    RUN_TEST(test_false_sync_with_short_candidate);
    RUN_TEST(test_unknown_type_dropped);
    RUN_TEST(test_esp_to_pc_types_are_not_accepted);
    RUN_TEST(test_wrong_length_for_type_dropped);
    RUN_TEST(test_stalled_partial_frame_is_discarded);
    RUN_TEST(test_tick_does_not_touch_idle_or_fresh_parser);
    RUN_TEST(test_fuzz_frames_survive_random_garbage);
    return UNITY_END();
}
