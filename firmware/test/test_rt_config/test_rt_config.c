#include <stdint.h>
#include <string.h>
#include <unity.h>

#include "config.h"
#include "protocol.h"
#include "rt_config.h"

static rtcfg_t c;

void setUp(void)
{
    rtcfg_defaults(&c);
}

void tearDown(void) {}

void test_defaults_come_from_config_h(void)
{
    TEST_ASSERT_EQUAL_UINT16(PROCON_CFG_MIN_GAP_MS, c.min_gap_ms);
    TEST_ASSERT_EQUAL_UINT8(PROCON_CFG_SEND_MODE, c.send_mode);
    TEST_ASSERT_EQUAL_UINT8(PROCON_CFG_GYRO_MODE, c.gyro_mode);
    TEST_ASSERT_EQUAL_UINT8(PROCON_CFG_ALLOW_SNIFF, c.allow_sniff);
    /* the documented defaults (PROTOCOL.md / the brief) */
    TEST_ASSERT_EQUAL_UINT16(8, c.min_gap_ms);
    TEST_ASSERT_EQUAL_UINT8(1, c.send_mode);
    TEST_ASSERT_EQUAL_UINT8(2, c.gyro_mode);
    TEST_ASSERT_EQUAL_UINT8(1, c.allow_sniff);
    /* and every default is itself in range */
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_MIN_GAP, c.min_gap_ms));
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_SEND_MODE, c.send_mode));
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_GYRO_MODE, c.gyro_mode));
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_ALLOW_SNIFF, c.allow_sniff));
}

void test_min_gap_range_is_1_to_100(void)
{
    TEST_ASSERT_FALSE(rtcfg_valid(PROTO_CFG_MIN_GAP, 0));
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_MIN_GAP, 1));
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_MIN_GAP, 8));
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_MIN_GAP, 100));
    TEST_ASSERT_FALSE(rtcfg_valid(PROTO_CFG_MIN_GAP, 101));
    TEST_ASSERT_FALSE(rtcfg_valid(PROTO_CFG_MIN_GAP, 0xFFFF));
}

void test_enum_keys_ranges(void)
{
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_SEND_MODE, 0));
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_SEND_MODE, 1));
    TEST_ASSERT_FALSE(rtcfg_valid(PROTO_CFG_SEND_MODE, 2));

    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_GYRO_MODE, 0));
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_GYRO_MODE, 1));
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_GYRO_MODE, 2));
    TEST_ASSERT_FALSE(rtcfg_valid(PROTO_CFG_GYRO_MODE, 3));
    TEST_ASSERT_FALSE(rtcfg_valid(PROTO_CFG_GYRO_MODE, 256)); /* low byte would be 0: the u16 must be checked whole */

    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_ALLOW_SNIFF, 0));
    TEST_ASSERT_TRUE(rtcfg_valid(PROTO_CFG_ALLOW_SNIFF, 1));
    TEST_ASSERT_FALSE(rtcfg_valid(PROTO_CFG_ALLOW_SNIFF, 2));
    TEST_ASSERT_FALSE(rtcfg_valid(PROTO_CFG_ALLOW_SNIFF, 257));
}

void test_unknown_keys_are_invalid(void)
{
    TEST_ASSERT_FALSE(rtcfg_valid(0x00, 1));
    TEST_ASSERT_FALSE(rtcfg_valid(0x05, 1));
    TEST_ASSERT_FALSE(rtcfg_valid(0x7F, 0));
    TEST_ASSERT_FALSE(rtcfg_valid(0xFE, 0));
    /* 0xFF is a command, not a stored key */
    TEST_ASSERT_FALSE(rtcfg_valid(PROTO_CFG_RESET, 0));
}

void test_apply_sets_each_key(void)
{
    TEST_ASSERT_EQUAL(RTCFG_SET, rtcfg_apply(&c, PROTO_CFG_MIN_GAP, 12));
    TEST_ASSERT_EQUAL_UINT16(12, c.min_gap_ms);
    TEST_ASSERT_EQUAL(RTCFG_SET, rtcfg_apply(&c, PROTO_CFG_SEND_MODE, 0));
    TEST_ASSERT_EQUAL_UINT8(0, c.send_mode);
    TEST_ASSERT_EQUAL(RTCFG_SET, rtcfg_apply(&c, PROTO_CFG_GYRO_MODE, 1));
    TEST_ASSERT_EQUAL_UINT8(1, c.gyro_mode);
    TEST_ASSERT_EQUAL(RTCFG_SET, rtcfg_apply(&c, PROTO_CFG_ALLOW_SNIFF, 0));
    TEST_ASSERT_EQUAL_UINT8(0, c.allow_sniff);
    /* the other keys stayed put while each one changed */
    TEST_ASSERT_EQUAL_UINT16(12, c.min_gap_ms);
}

void test_apply_rejects_out_of_range_and_leaves_everything(void)
{
    rtcfg_t before = c;
    TEST_ASSERT_EQUAL(RTCFG_REJECTED, rtcfg_apply(&c, PROTO_CFG_MIN_GAP, 0));
    TEST_ASSERT_EQUAL(RTCFG_REJECTED, rtcfg_apply(&c, PROTO_CFG_MIN_GAP, 101));
    TEST_ASSERT_EQUAL(RTCFG_REJECTED, rtcfg_apply(&c, PROTO_CFG_SEND_MODE, 2));
    TEST_ASSERT_EQUAL(RTCFG_REJECTED, rtcfg_apply(&c, PROTO_CFG_GYRO_MODE, 3));
    TEST_ASSERT_EQUAL(RTCFG_REJECTED, rtcfg_apply(&c, PROTO_CFG_ALLOW_SNIFF, 2));
    TEST_ASSERT_EQUAL(RTCFG_REJECTED, rtcfg_apply(&c, 0x42, 1));
    TEST_ASSERT_EQUAL_MEMORY(&before, &c, sizeof(c));
}

void test_reset_restores_every_default_and_ignores_value(void)
{
    rtcfg_apply(&c, PROTO_CFG_MIN_GAP, 40);
    rtcfg_apply(&c, PROTO_CFG_SEND_MODE, 0);
    rtcfg_apply(&c, PROTO_CFG_GYRO_MODE, 0);
    rtcfg_apply(&c, PROTO_CFG_ALLOW_SNIFF, 0);
    TEST_ASSERT_EQUAL(RTCFG_RESET, rtcfg_apply(&c, PROTO_CFG_RESET, 0xBEEF));
    rtcfg_t d;
    rtcfg_defaults(&d);
    TEST_ASSERT_EQUAL_MEMORY(&d, &c, sizeof(c));
}

void test_get_reads_back_each_key(void)
{
    uint16_t v = 0xFFFF;
    rtcfg_apply(&c, PROTO_CFG_MIN_GAP, 33);
    TEST_ASSERT_TRUE(rtcfg_get(&c, PROTO_CFG_MIN_GAP, &v));
    TEST_ASSERT_EQUAL_UINT16(33, v);
    TEST_ASSERT_TRUE(rtcfg_get(&c, PROTO_CFG_SEND_MODE, &v));
    TEST_ASSERT_EQUAL_UINT16(1, v);
    TEST_ASSERT_TRUE(rtcfg_get(&c, PROTO_CFG_GYRO_MODE, &v));
    TEST_ASSERT_EQUAL_UINT16(2, v);
    TEST_ASSERT_TRUE(rtcfg_get(&c, PROTO_CFG_ALLOW_SNIFF, &v));
    TEST_ASSERT_EQUAL_UINT16(1, v);
    v = 7;
    TEST_ASSERT_FALSE(rtcfg_get(&c, PROTO_CFG_RESET, &v));
    TEST_ASSERT_FALSE(rtcfg_get(&c, 0x09, &v));
    TEST_ASSERT_EQUAL_UINT16(7, v);
}

void test_sanitize_replaces_only_the_bad_fields(void)
{
    c.min_gap_ms = 500;
    c.send_mode = 0;
    c.gyro_mode = 9;
    c.allow_sniff = 0;
    rtcfg_sanitize(&c);
    TEST_ASSERT_EQUAL_UINT16(PROCON_CFG_MIN_GAP_MS, c.min_gap_ms);
    TEST_ASSERT_EQUAL_UINT8(0, c.send_mode); /* valid: kept */
    TEST_ASSERT_EQUAL_UINT8(PROCON_CFG_GYRO_MODE, c.gyro_mode);
    TEST_ASSERT_EQUAL_UINT8(0, c.allow_sniff);

    c.min_gap_ms = 0;
    c.send_mode = 7;
    c.allow_sniff = 3;
    rtcfg_sanitize(&c);
    TEST_ASSERT_EQUAL_UINT16(PROCON_CFG_MIN_GAP_MS, c.min_gap_ms);
    TEST_ASSERT_EQUAL_UINT8(PROCON_CFG_SEND_MODE, c.send_mode);
    TEST_ASSERT_EQUAL_UINT8(PROCON_CFG_ALLOW_SNIFF, c.allow_sniff);
}

int main(void)
{
    UNITY_BEGIN();
    RUN_TEST(test_defaults_come_from_config_h);
    RUN_TEST(test_min_gap_range_is_1_to_100);
    RUN_TEST(test_enum_keys_ranges);
    RUN_TEST(test_unknown_keys_are_invalid);
    RUN_TEST(test_apply_sets_each_key);
    RUN_TEST(test_apply_rejects_out_of_range_and_leaves_everything);
    RUN_TEST(test_reset_restores_every_default_and_ignores_value);
    RUN_TEST(test_get_reads_back_each_key);
    RUN_TEST(test_sanitize_replaces_only_the_bad_fields);
    return UNITY_END();
}
