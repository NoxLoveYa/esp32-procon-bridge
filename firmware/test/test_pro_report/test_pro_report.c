#include <stdint.h>
#include <string.h>
#include <unity.h>

#include "config.h"
#include "pro_report.h"
#include "spi_image.h"

static const uint8_t k_mac[6] = {0x7C, 0xBB, 0x8A, 0x12, 0x34, 0x56};

static pro_t pro;
static pro_input_t in;
static pro_result_t res;

void setUp(void)
{
    pro_init(&pro, k_mac);
    pro_session_reset(&pro);
    pro_input_neutral(&in);
    memset(&res, 0, sizeof(res));
}

void tearDown(void) {}

/* Build an output report 0x01 body: packet number, rumble, subcommand, arguments. */
static size_t output01(uint8_t *out, uint8_t sub, const uint8_t *args, size_t nargs)
{
    memset(out, 0, 10);
    out[0] = 0x05;
    static const uint8_t neutral_rumble[8] = {0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40};
    memcpy(&out[1], neutral_rumble, 8);
    out[9] = sub;
    if (nargs) {
        memcpy(&out[10], args, nargs);
    }
    return 10 + nargs;
}

static void send_sub(uint8_t sub, const uint8_t *args, size_t nargs, uint32_t now_ms)
{
    uint8_t buf[64];
    size_t n = output01(buf, sub, args, nargs);
    pro_handle_output(&pro, 0x01, buf, n, &in, 0x42, now_ms, &res);
}

/* Decode the 12-bit values of a stick calibration group exactly as spi_flash_notes.md does. */
static void decode_cal(const uint8_t *c, uint16_t v[6])
{
    v[0] = (uint16_t)(((c[1] << 8) & 0xF00) | c[0]);
    v[1] = (uint16_t)((c[2] << 4) | (c[1] >> 4));
    v[2] = (uint16_t)(((c[4] << 8) & 0xF00) | c[3]);
    v[3] = (uint16_t)((c[5] << 4) | (c[4] >> 4));
    v[4] = (uint16_t)(((c[7] << 8) & 0xF00) | c[6]);
    v[5] = (uint16_t)((c[8] << 4) | (c[7] >> 4));
}

/* ---- input / report 0x30 ---- */

void test_neutral_input(void)
{
    TEST_ASSERT_EQUAL_HEX8_ARRAY(((uint8_t[]){0, 0, 0}), in.buttons, 3);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(((uint8_t[]){0x00, 0x08, 0x80}), in.lstick, 3);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(((uint8_t[]){0x00, 0x08, 0x80}), in.rstick, 3);
    /* Resting IMU, PROTOCOL.md: accel (-688, 0, 4038), gyro 0, the same in all 3 samples. */
    for (int s = 0; s < 3; s++) {
        TEST_ASSERT_EQUAL_HEX8_ARRAY(((uint8_t[]){0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F, 0, 0, 0, 0, 0, 0}),
                                     &in.imu[s * 12], 12);
    }
    int16_t ax = (int16_t)(in.imu[0] | (in.imu[1] << 8));
    int16_t az = (int16_t)(in.imu[4] | (in.imu[5] << 8));
    TEST_ASSERT_EQUAL_INT16(-688, ax);
    TEST_ASSERT_EQUAL_INT16(4038, az);
}

/* ---- IMU in the 0x30 report: order and timing ---- */

#define MS(x) ((x) * 1000u) /* elapsed time is passed in microseconds */

static void put_i16(uint8_t *p, int16_t v)
{
    p[0] = (uint8_t)((uint16_t)v & 0xFF);
    p[1] = (uint8_t)(((uint16_t)v >> 8) & 0xFF);
}

static int16_t get_i16(const uint8_t *p)
{
    return (int16_t)(uint16_t)(p[0] | (p[1] << 8));
}

/* Sample i of the INPUT frame (oldest first): accel (10i+1, 10i+2, 10i+3), gyro (100i+1, 100i+2, 100i+3). */
static void fill_distinct_imu(void)
{
    for (int i = 0; i < 3; i++) {
        for (int a = 0; a < 3; a++) {
            put_i16(&in.imu[i * 12 + a * 2], (int16_t)(10 * i + a + 1));
            put_i16(&in.imu[i * 12 + 6 + a * 2], (int16_t)(100 * i + a + 1));
        }
    }
}

/* Index of the INPUT-frame sample that report slot `slot` must carry. */
static int expected_source(int slot)
{
    return PROCON_IMU_NEWEST_FIRST ? 2 - slot : slot;
}

void test_report_imu_sample_order(void)
{
    pro.imu_enabled = true;
    fill_distinct_imu();
    uint8_t out[PRO_REPORT_LEN];
    pro_build_full(&pro, &in, 0, MS(PROCON_IMU_REPORT_MS), PRO_GYRO_OVER, out);
    for (int slot = 0; slot < 3; slot++) {
        TEST_ASSERT_EQUAL_HEX8_ARRAY(&in.imu[expected_source(slot) * 12], &out[12 + slot * 12], 12);
    }
#if PROCON_IMU_NEWEST_FIRST
    /* newest first: the last INPUT sample (the newest) leads the report */
    TEST_ASSERT_EQUAL_INT16(21, get_i16(&out[12]));
    TEST_ASSERT_EQUAL_INT16(201, get_i16(&out[12 + 6]));
    TEST_ASSERT_EQUAL_INT16(1, get_i16(&out[12 + 24]));
#else
    TEST_ASSERT_EQUAL_INT16(1, get_i16(&out[12]));
#endif
}

void test_report_gyro_scaled_when_interval_is_stretched(void)
{
    pro.imu_enabled = true;
    fill_distinct_imu();
    uint8_t before[sizeof(in.imu)];
    memcpy(before, in.imu, sizeof(before));
    uint8_t out[PRO_REPORT_LEN];

    /* 30 ms = twice the motion the Switch assumes: gyro x2, accel untouched. */
    pro_build_full(&pro, &in, 0, MS(2 * PROCON_IMU_REPORT_MS), PRO_GYRO_OVER, out);
    for (int slot = 0; slot < 3; slot++) {
        const uint8_t *src = &in.imu[expected_source(slot) * 12];
        const uint8_t *dst = &out[12 + slot * 12];
        for (int a = 0; a < 3; a++) {
            TEST_ASSERT_EQUAL_INT16(get_i16(&src[a * 2]), get_i16(&dst[a * 2]));
            TEST_ASSERT_EQUAL_INT16(2 * get_i16(&src[6 + a * 2]), get_i16(&dst[6 + a * 2]));
        }
    }
    /* 66 ms (handshake pace): x 66/15 = 4.4, rounded to nearest. 201 * 66 / 15 = 884.4 */
    pro_build_full(&pro, &in, 0, MS(66), PRO_GYRO_OVER, out);
    int newest = expected_source(0);
    TEST_ASSERT_EQUAL_INT16((int16_t)((100 * newest + 1) * 66 / 15), get_i16(&out[12 + 6]));

    /* the stored INPUT frame is not touched */
    TEST_ASSERT_EQUAL_HEX8_ARRAY(before, in.imu, sizeof(before));
}

void test_report_gyro_not_scaled_at_or_below_15ms(void)
{
    pro.imu_enabled = true;
    fill_distinct_imu();
    uint8_t a[PRO_REPORT_LEN], b[PRO_REPORT_LEN];
    pro_build_full(&pro, &in, 0, MS(PROCON_IMU_REPORT_MS), PRO_GYRO_OVER, a);
    pro_build_full(&pro, &in, 0, MS(8), PRO_GYRO_OVER, b);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(a, b, PRO_REPORT_LEN);
    for (int slot = 0; slot < 3; slot++) {
        TEST_ASSERT_EQUAL_HEX8_ARRAY(&in.imu[expected_source(slot) * 12], &a[12 + slot * 12], 12);
    }
}

void test_report_gyro_scaling_saturates_and_handles_negatives(void)
{
    pro.imu_enabled = true;
    memset(in.imu, 0, sizeof(in.imu));
    /* newest sample in the INPUT frame is sample 2; put the test values in all three */
    for (int i = 0; i < 3; i++) {
        put_i16(&in.imu[i * 12 + 6], 20000);   /* gyro X, saturates high */
        put_i16(&in.imu[i * 12 + 8], -20000);  /* gyro Y, saturates low */
        put_i16(&in.imu[i * 12 + 10], -3);     /* gyro Z: -3 * 2 = -6 */
        put_i16(&in.imu[i * 12 + 2], 30000);   /* accel Y must stay */
    }
    uint8_t out[PRO_REPORT_LEN];
    pro_build_full(&pro, &in, 0, MS(30), PRO_GYRO_OVER, out);
    for (int slot = 0; slot < 3; slot++) {
        const uint8_t *s = &out[12 + slot * 12];
        TEST_ASSERT_EQUAL_INT16(30000, get_i16(&s[2]));
        TEST_ASSERT_EQUAL_INT16(32767, get_i16(&s[6]));
        TEST_ASSERT_EQUAL_INT16(-32768, get_i16(&s[8]));
        TEST_ASSERT_EQUAL_INT16(-6, get_i16(&s[10]));
    }
}

void test_report_neutral_imu_is_unchanged_by_scaling(void)
{
    pro.imu_enabled = true;
    uint8_t out[PRO_REPORT_LEN];
    pro_build_full(&pro, &in, 0, MS(100), PRO_GYRO_ALWAYS, out); /* neutral input: gyro 0, accel is not scaled */
    for (int slot = 0; slot < 3; slot++) {
        TEST_ASSERT_EQUAL_HEX8_ARRAY(((uint8_t[]){0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F, 0, 0, 0, 0, 0, 0}),
                                     &out[12 + slot * 12], 12);
    }
}

void test_elapsed_ms_is_real_time_since_last_send_capped(void)
{
    /* times in microseconds */
    TEST_ASSERT_EQUAL_UINT32(MS(66), pro_elapsed_us(5000000, 0, MS(66)));                      /* nothing sent yet: nominal */
    TEST_ASSERT_EQUAL_UINT32(MS(15), pro_elapsed_us(5015000, 5000000, MS(66)));
    TEST_ASSERT_EQUAL_UINT32(MS(45), pro_elapsed_us(5060000, 5015000, MS(15)));                /* after the 45 ms back-off */
    TEST_ASSERT_EQUAL_UINT32(MS(PROCON_IMU_ELAPSED_MAX_MS),
                             pro_elapsed_us(5400000, 5000000, MS(15)));                         /* 250 ms sniff pause: capped */
    TEST_ASSERT_EQUAL_UINT32(1010, pro_elapsed_us(1000, 0xFFFFFFF6u, MS(15)));                 /* 32-bit clock wrapped */
    TEST_ASSERT_EQUAL_UINT32(MS(15), pro_elapsed_us(5000000, 5010000, MS(15)));                /* clock behind: nominal */
    TEST_ASSERT_EQUAL_UINT32(8000, pro_elapsed_us(1008000, 1000000, MS(15)));                  /* 8 ms: not rounded to ms */

    /* a 250 ms pause no longer loses motion: gyro x100/15 instead of x1 */
    pro.imu_enabled = true;
    fill_distinct_imu();
    uint8_t out[PRO_REPORT_LEN];
    pro_build_full(&pro, &in, 0, pro_elapsed_us(5400000, 5000000, MS(15)), PRO_GYRO_OVER, out);
    int newest = expected_source(0);
    TEST_ASSERT_EQUAL_INT16((int16_t)((100 * newest + 1) * 100 / 15), get_i16(&out[12 + 6]));
}

/* ---- gyro scaling modes (CONFIG key 0x03) ---- */

static int16_t gyro_y_slot0(uint32_t elapsed_us, uint8_t mode)
{
    uint8_t out[PRO_REPORT_LEN];
    pro_build_full(&pro, &in, 0, elapsed_us, mode, out);
    return get_i16(&out[12 + 8]); /* newest sample's gyro Y when sorted newest first */
}

void test_gyro_mode0_never_scales(void)
{
    pro.imu_enabled = true;
    memset(in.imu, 0, sizeof(in.imu));
    for (int i = 0; i < 3; i++) {
        put_i16(&in.imu[i * 12 + 8], 1500);
    }
    TEST_ASSERT_EQUAL_INT16(1500, gyro_y_slot0(MS(8), PRO_GYRO_NONE));
    TEST_ASSERT_EQUAL_INT16(1500, gyro_y_slot0(MS(15), PRO_GYRO_NONE));
    TEST_ASSERT_EQUAL_INT16(1500, gyro_y_slot0(MS(45), PRO_GYRO_NONE));
    TEST_ASSERT_EQUAL_INT16(1500, gyro_y_slot0(MS(100), PRO_GYRO_NONE));
}

void test_gyro_mode1_scales_up_only_above_15ms(void)
{
    pro.imu_enabled = true;
    memset(in.imu, 0, sizeof(in.imu));
    for (int i = 0; i < 3; i++) {
        put_i16(&in.imu[i * 12 + 8], 1500);
    }
    TEST_ASSERT_EQUAL_INT16(1500, gyro_y_slot0(MS(1), PRO_GYRO_OVER));
    TEST_ASSERT_EQUAL_INT16(1500, gyro_y_slot0(MS(8), PRO_GYRO_OVER));
    TEST_ASSERT_EQUAL_INT16(1500, gyro_y_slot0(MS(15), PRO_GYRO_OVER)); /* exactly 15: not above */
    TEST_ASSERT_EQUAL_INT16(1500 * 15001 / 15000, gyro_y_slot0(15001, PRO_GYRO_OVER)); /* 15.001 ms: rounds to 1500 */
    TEST_ASSERT_EQUAL_INT16(3000, gyro_y_slot0(MS(30), PRO_GYRO_OVER));
    TEST_ASSERT_EQUAL_INT16(10000, gyro_y_slot0(MS(100), PRO_GYRO_OVER));
}

void test_gyro_mode2_always_scales_both_ways(void)
{
    pro.imu_enabled = true;
    memset(in.imu, 0, sizeof(in.imu));
    for (int i = 0; i < 3; i++) {
        put_i16(&in.imu[i * 12 + 8], 1500);
    }
    TEST_ASSERT_EQUAL_INT16(800, gyro_y_slot0(MS(8), PRO_GYRO_ALWAYS));   /* 1500 * 8/15 */
    TEST_ASSERT_EQUAL_INT16(100, gyro_y_slot0(MS(1), PRO_GYRO_ALWAYS));   /* 1500 * 1/15 */
    TEST_ASSERT_EQUAL_INT16(1500, gyro_y_slot0(MS(15), PRO_GYRO_ALWAYS));
    TEST_ASSERT_EQUAL_INT16(3000, gyro_y_slot0(MS(30), PRO_GYRO_ALWAYS));
    TEST_ASSERT_EQUAL_INT16(10000, gyro_y_slot0(MS(100), PRO_GYRO_ALWAYS));
    /* sub-millisecond precision: 4.5 ms */
    TEST_ASSERT_EQUAL_INT16(450, gyro_y_slot0(4500, PRO_GYRO_ALWAYS));    /* 1500 * 4500/15000 */
    /* negative values scale symmetrically, rounded to nearest */
    memset(in.imu, 0, sizeof(in.imu));
    for (int i = 0; i < 3; i++) {
        put_i16(&in.imu[i * 12 + 8], -1501);
    }
    TEST_ASSERT_EQUAL_INT16(-801, gyro_y_slot0(MS(8), PRO_GYRO_ALWAYS));  /* -1501*8/15 = -800.53 */
}

void test_gyro_modes_never_touch_accel_and_neutral_stays_neutral(void)
{
    pro.imu_enabled = true;
    fill_distinct_imu();
    uint8_t before[sizeof(in.imu)];
    memcpy(before, in.imu, sizeof(before));
    for (uint8_t mode = PRO_GYRO_NONE; mode <= PRO_GYRO_ALWAYS; mode++) {
        uint8_t out[PRO_REPORT_LEN];
        pro_build_full(&pro, &in, 0, MS(8), mode, out);
        for (int slot = 0; slot < 3; slot++) {
            TEST_ASSERT_EQUAL_HEX8_ARRAY(&in.imu[expected_source(slot) * 12], &out[12 + slot * 12], 6); /* accel */
        }
    }
    TEST_ASSERT_EQUAL_HEX8_ARRAY(before, in.imu, sizeof(before));

    pro_input_neutral(&in); /* gyro 0 times anything is 0 */
    uint8_t out[PRO_REPORT_LEN];
    pro_build_full(&pro, &in, 0, MS(8), PRO_GYRO_ALWAYS, out);
    for (int slot = 0; slot < 3; slot++) {
        TEST_ASSERT_EQUAL_HEX8_ARRAY(&in.imu[0], &out[12 + slot * 12], 12);
    }
}

void test_gyro_saturates_in_always_mode(void)
{
    pro.imu_enabled = true;
    memset(in.imu, 0, sizeof(in.imu));
    for (int i = 0; i < 3; i++) {
        put_i16(&in.imu[i * 12 + 6], 30000);
        put_i16(&in.imu[i * 12 + 8], -30000);
    }
    uint8_t out[PRO_REPORT_LEN];
    pro_build_full(&pro, &in, 0, MS(100), PRO_GYRO_ALWAYS, out);
    TEST_ASSERT_EQUAL_INT16(32767, get_i16(&out[12 + 6]));
    TEST_ASSERT_EQUAL_INT16(-32768, get_i16(&out[12 + 8]));
}

void test_full_report_layout(void)
{
    pro.imu_enabled = true;
    in.buttons[0] = 0x08; /* A */
    in.buttons[1] = 0x02; /* Plus */
    in.buttons[2] = 0x80; /* ZL */
    in.lstick[0] = 1;
    in.lstick[1] = 2;
    in.lstick[2] = 3;
    in.rstick[0] = 4;
    in.rstick[1] = 5;
    in.rstick[2] = 6;
    for (int i = 0; i < 36; i++) {
        in.imu[i] = (uint8_t)(0xA0 + i);
    }
    uint8_t out[PRO_REPORT_LEN];
    pro_build_full(&pro, &in, 0x77, MS(PROCON_IMU_REPORT_MS), PRO_GYRO_ALWAYS, out);
    TEST_ASSERT_EQUAL_HEX8(0x77, out[0]);
    TEST_ASSERT_EQUAL_HEX8(PROCON_BATTERY_BYTE, out[1]);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(in.buttons, &out[2], 3);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(in.lstick, &out[5], 3);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(in.rstick, &out[8], 3);
    TEST_ASSERT_EQUAL_HEX8(PROCON_VIBRATOR_BYTE, out[11]);
    /* IMU samples keep their bytes; only their order depends on PROCON_IMU_NEWEST_FIRST. */
    for (int slot = 0; slot < 3; slot++) {
        int src = PROCON_IMU_NEWEST_FIRST ? 2 - slot : slot;
        TEST_ASSERT_EQUAL_HEX8_ARRAY(&in.imu[src * 12], &out[12 + slot * 12], 12);
    }
}

void test_full_report_zero_imu_until_enabled(void)
{
    uint8_t out[PRO_REPORT_LEN];
    pro_build_full(&pro, &in, 0, MS(PROCON_IMU_REPORT_MS), PRO_GYRO_ALWAYS, out);
    for (int i = 12; i < PRO_REPORT_LEN; i++) {
        TEST_ASSERT_EQUAL_HEX8(0, out[i]);
    }
    const uint8_t on = 1;
    send_sub(0x40, &on, 1, 0);
    pro_build_full(&pro, &in, 0, MS(PROCON_IMU_REPORT_MS), PRO_GYRO_ALWAYS, out);
    /* neutral input: three identical samples, so the order does not matter here */
    TEST_ASSERT_EQUAL_HEX8_ARRAY(in.imu, &out[12], 36);
}

/* ---- subcommand replies ---- */

void test_device_info(void)
{
    send_sub(0x02, NULL, 0, 0);
    TEST_ASSERT_TRUE(res.has_reply);
    TEST_ASSERT_EQUAL_HEX8(0x21, res.reply_id);
    const uint8_t *r = res.reply;
    TEST_ASSERT_EQUAL_HEX8(0x42, r[0]);                  /* timer */
    TEST_ASSERT_EQUAL_HEX8(0x82, r[12]);                 /* ack with data */
    TEST_ASSERT_EQUAL_HEX8(0x02, r[13]);                 /* echoed subcommand */
    TEST_ASSERT_EQUAL_HEX8(0x03, r[14]);                 /* firmware 3.72 */
    TEST_ASSERT_EQUAL_HEX8(0x48, r[15]);
    TEST_ASSERT_EQUAL_HEX8(0x03, r[16]);                 /* Pro Controller */
    TEST_ASSERT_EQUAL_HEX8(0x02, r[17]);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(k_mac, &r[18], 6);      /* our BD address */
    TEST_ASSERT_EQUAL_HEX8(0x01, r[24]);
    TEST_ASSERT_EQUAL_HEX8(0x01, r[25]);                 /* colors from SPI */
}

void test_reply_carries_current_input(void)
{
    in.buttons[0] = 0x04;
    in.lstick[1] = 0x08;
    send_sub(0x08, NULL, 0, 0);
    TEST_ASSERT_EQUAL_HEX8(0x04, res.reply[2]);
    TEST_ASSERT_EQUAL_HEX8(0x08, res.reply[6]);
    TEST_ASSERT_EQUAL_HEX8(0x80, res.reply[12]);
    TEST_ASSERT_EQUAL_HEX8(0x08, res.reply[13]);
}

void test_shipment_and_other_plain_acks(void)
{
    const uint8_t plain[] = {0x08, 0x07, 0x20, 0x22, 0x38, 0x41};
    for (size_t i = 0; i < sizeof(plain); i++) {
        send_sub(plain[i], NULL, 0, 0);
        TEST_ASSERT_TRUE(res.has_reply);
        TEST_ASSERT_EQUAL_HEX8(0x80, res.reply[12]);
        TEST_ASSERT_EQUAL_HEX8(plain[i], res.reply[13]);
    }
}

void test_unknown_subcommand_gets_generic_ack(void)
{
    send_sub(0x7E, NULL, 0, 0);
    TEST_ASSERT_TRUE(res.has_reply);
    TEST_ASSERT_EQUAL_HEX8(0x80, res.reply[12]);
    TEST_ASSERT_EQUAL_HEX8(0x7E, res.reply[13]);
    TEST_ASSERT_EQUAL_HEX8(0x03, res.reply[14]);
}

void test_trigger_times(void)
{
    send_sub(0x04, NULL, 0, 0);
    TEST_ASSERT_EQUAL_HEX8(0x83, res.reply[12]);
    TEST_ASSERT_EQUAL_HEX8(0x04, res.reply[13]);
}

void test_nfc_ir_config_and_state(void)
{
    send_sub(0x21, NULL, 0, 0);
    TEST_ASSERT_EQUAL_HEX8(0xA0, res.reply[12]);
    TEST_ASSERT_EQUAL_HEX8(0x21, res.reply[13]);
    TEST_ASSERT_EQUAL_HEX8(0x01, res.reply[14]);
    TEST_ASSERT_EQUAL_HEX8(0xC8, res.reply[47]);
    const uint8_t suspend = 0;
    send_sub(0x22, &suspend, 1, 0);
    TEST_ASSERT_EQUAL_HEX8(0x80, res.reply[12]);
}

void test_spi_read_reply_format(void)
{
    /* Read 0x13 bytes at 0x6050: echoes address and size, then data. */
    const uint8_t args[] = {0x50, 0x60, 0x00, 0x00, 0x0D};
    send_sub(0x10, args, sizeof(args), 0);
    const uint8_t *r = res.reply;
    TEST_ASSERT_EQUAL_HEX8(0x90, r[12]);
    TEST_ASSERT_EQUAL_HEX8(0x10, r[13]);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(args, &r[14], 5);
    const uint8_t body[3] = {PROCON_BODY_RGB};
    const uint8_t buttons[3] = {PROCON_BUTTONS_RGB};
    TEST_ASSERT_EQUAL_HEX8_ARRAY(body, &r[19], 3);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(buttons, &r[22], 3);
}

void test_spi_read_size_is_clamped(void)
{
    const uint8_t args[] = {0x00, 0x60, 0x00, 0x00, 0xFF};
    send_sub(0x10, args, sizeof(args), 0);
    TEST_ASSERT_EQUAL_HEX8(SPI_READ_MAX, res.reply[18]);
}

void test_spi_read_truncated_args_get_generic_ack(void)
{
    const uint8_t args[] = {0x00, 0x60};
    send_sub(0x10, args, sizeof(args), 0);
    TEST_ASSERT_EQUAL_HEX8(0x80, res.reply[12]);
}

void test_spi_write_is_refused(void)
{
    const uint8_t args[] = {0x00, 0x80, 0x00, 0x00, 0x01, 0xAA};
    send_sub(0x11, args, sizeof(args), 0);
    TEST_ASSERT_EQUAL_HEX8(0x80, res.reply[12]);
    TEST_ASSERT_EQUAL_HEX8(0x01, res.reply[14]); /* write protected */
}

/* ---- virtual SPI image ---- */

void test_spi_serial_is_ascii(void)
{
    uint8_t s[16];
    spi_image_read(0x6000, 16, s);
    TEST_ASSERT_TRUE(s[0] < 0x80);
    TEST_ASSERT_EQUAL_HEX8('X', s[0]);
    for (int i = 0; i < 16; i++) {
        TEST_ASSERT_TRUE(s[i] == 0 || (s[i] >= '0' && s[i] <= 'Z'));
    }
}

void test_spi_device_type_and_color_flag(void)
{
    uint8_t b;
    spi_image_read(0x6012, 1, &b);
    TEST_ASSERT_EQUAL_HEX8(0x03, b);
    spi_image_read(0x601B, 1, &b);
    TEST_ASSERT_EQUAL_HEX8(0x01, b);
}

void test_spi_stick_calibration_is_centered_and_passes_switch_sanity_check(void)
{
    uint8_t cal[0x19];
    spi_image_read(0x603D, 0x19, cal);
    uint16_t l[6], r[6];
    decode_cal(&cal[0], l);
    decode_cal(&cal[9], r);
    /* Left: xmax, ymax, xcenter, ycenter, xmin, ymin. Right: xcenter, ycenter, xmin, ymin, xmax, ymax. */
    TEST_ASSERT_EQUAL_HEX16(0x800, l[2]);
    TEST_ASSERT_EQUAL_HEX16(0x800, l[3]);
    TEST_ASSERT_EQUAL_HEX16(0x800, r[0]);
    TEST_ASSERT_EQUAL_HEX16(0x800, r[1]);
    /* spi_flash_notes.md: Pro Controller needs Y max, X min, Y min deltas >= 0x542 and X max >= 0x4D5. */
    TEST_ASSERT_TRUE(l[0] >= 0x4D5 && l[1] >= 0x542 && l[4] >= 0x542 && l[5] >= 0x542);
    TEST_ASSERT_TRUE(r[4] >= 0x4D5 && r[5] >= 0x542 && r[2] >= 0x542 && r[3] >= 0x542);
}

void test_spi_user_calibration_is_absent(void)
{
    uint8_t u[0x24];
    spi_image_read(0x8010, 0x18, u);
    spi_image_read(0x8028, 0x0C, u + 0x18);
    for (size_t i = 0; i < sizeof(u); i++) {
        TEST_ASSERT_EQUAL_HEX8(0xFF, u[i]); /* no B2 A1 magic anywhere */
    }
    uint8_t magic;
    spi_image_read(0x8010, 1, &magic);
    TEST_ASSERT_NOT_EQUAL(0xB2, magic);
    spi_image_read(0x801B, 1, &magic);
    TEST_ASSERT_NOT_EQUAL(0xB2, magic);
    spi_image_read(0x8026, 1, &magic);
    TEST_ASSERT_NOT_EQUAL(0xB2, magic);
}

void test_spi_unmapped_reads_ff_and_oversize_is_clamped(void)
{
    uint8_t b[SPI_READ_MAX + 4];
    memset(b, 0, sizeof(b));
    spi_image_read(0x1000, SPI_READ_MAX, b);
    for (int i = 0; i < SPI_READ_MAX; i++) {
        TEST_ASSERT_EQUAL_HEX8(0xFF, b[i]);
    }
    memset(b, 0xEE, sizeof(b));
    spi_image_read(0x6000, 0xFF, b);
    TEST_ASSERT_EQUAL_HEX8(0xEE, b[SPI_READ_MAX]); /* nothing written past the clamp */
}

void test_spi_imu_calibration_scale_and_horizontal_offsets(void)
{
    uint8_t c[24];
    spi_image_read(0x6020, 24, c);
    /* accel scale 0x4000 on all axes, gyro scale 0x343B */
    TEST_ASSERT_EQUAL_HEX8(0x00, c[6]);
    TEST_ASSERT_EQUAL_HEX8(0x40, c[7]);
    TEST_ASSERT_EQUAL_HEX8(0x3B, c[18]);
    TEST_ASSERT_EQUAL_HEX8(0x34, c[19]);
    for (int i = 0; i < 3; i++) {
        TEST_ASSERT_EQUAL_HEX8(0x00, c[6 + 2 * i]);  /* accel scale X Y Z = 0x4000 */
        TEST_ASSERT_EQUAL_HEX8(0x40, c[7 + 2 * i]);
        TEST_ASSERT_EQUAL_HEX8(0x3B, c[18 + 2 * i]); /* gyro scale X Y Z = 0x343B */
        TEST_ASSERT_EQUAL_HEX8(0x34, c[19 + 2 * i]);
    }
    /* origins are zero: the PC sends gyro 0 at rest, any origin would show up as drift */
    for (int i = 0; i < 6; i++) {
        TEST_ASSERT_EQUAL_HEX8(0x00, c[i]);       /* accel origin X Y Z */
        TEST_ASSERT_EQUAL_HEX8(0x00, c[12 + i]);  /* gyro origin X Y Z */
    }
    uint8_t h[24];
    spi_image_read(0x6080, 24, h);
    /* PROTOCOL.md: horizontal offsets 50 FD 00 00 C6 0F (-688, 0, 4038) */
    TEST_ASSERT_EQUAL_HEX8_ARRAY(((uint8_t[]){0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F}), h, 6);
}

/* ---- state set by subcommands ---- */

void test_input_mode_and_streaming_ready(void)
{
    TEST_ASSERT_FALSE(pro_streaming_ready(&pro, 10000));
    const uint8_t mode = 0x30;
    send_sub(0x03, &mode, 1, 1000);
    TEST_ASSERT_EQUAL_HEX8(0x03, res.reply[13]);
    TEST_ASSERT_EQUAL_HEX8(0x30, pro.mode);
    TEST_ASSERT_FALSE(pro_streaming_ready(&pro, 1100));

    const uint8_t zero = 0;
    send_sub(0x30, &zero, 1, 1200); /* the Switch first sets all lights off */
    TEST_ASSERT_FALSE(pro_streaming_ready(&pro, 1300));
    TEST_ASSERT_FALSE(res.lights_changed);

    const uint8_t player1 = 0x01;
    send_sub(0x30, &player1, 1, 1400);
    TEST_ASSERT_TRUE(res.lights_changed);
    TEST_ASSERT_EQUAL_HEX8(0x01, pro.player_lights);
    TEST_ASSERT_TRUE(pro_streaming_ready(&pro, 1500));
}

void test_streaming_ready_fallback_timeout(void)
{
    const uint8_t mode = 0x30;
    send_sub(0x03, &mode, 1, 5000);
    TEST_ASSERT_FALSE(pro_streaming_ready(&pro, 5000 + PROCON_HANDSHAKE_MAX_MS - 1));
    TEST_ASSERT_TRUE(pro_streaming_ready(&pro, 5000 + PROCON_HANDSHAKE_MAX_MS));
}

void test_other_input_modes_do_not_start_streaming(void)
{
    const uint8_t mode = 0x3F;
    send_sub(0x03, &mode, 1, 0);
    const uint8_t player1 = 0x01;
    send_sub(0x30, &player1, 1, 0);
    TEST_ASSERT_FALSE(pro_streaming_ready(&pro, 100000));
}

void test_player_lights_roundtrip(void)
{
    const uint8_t lights = 0x0F;
    send_sub(0x30, &lights, 1, 0);
    TEST_ASSERT_EQUAL_HEX8(0x0F, pro.player_lights);
    send_sub(0x31, NULL, 0, 0);
    TEST_ASSERT_EQUAL_HEX8(0xB0, res.reply[12]);
    TEST_ASSERT_EQUAL_HEX8(0x0F, res.reply[14]);
    TEST_ASSERT_FALSE(res.lights_changed);
}

void test_vibration_and_imu_flags(void)
{
    const uint8_t on = 1, off = 0;
    send_sub(0x48, &on, 1, 0);
    TEST_ASSERT_TRUE(pro.vibration_enabled);
    send_sub(0x40, &on, 1, 0);
    TEST_ASSERT_TRUE(pro.imu_enabled);
    send_sub(0x40, &off, 1, 0);
    TEST_ASSERT_FALSE(pro.imu_enabled);
}

void test_hci_disconnect_request(void)
{
    const uint8_t arg = 0x00;
    send_sub(0x06, &arg, 1, 0);
    TEST_ASSERT_TRUE(res.request_disconnect);
    const uint8_t reboot = 0x01;
    send_sub(0x06, &reboot, 1, 0);
    TEST_ASSERT_FALSE(res.request_disconnect);
}

void test_bluetooth_pairing_subcommand(void)
{
    const uint8_t host[] = {0x01, 0x16, 0x30, 0xAA, 0x82, 0xBB, 0x98};
    send_sub(0x01, host, sizeof(host), 0);
    TEST_ASSERT_EQUAL_HEX8(0x81, res.reply[12]);
    TEST_ASSERT_EQUAL_HEX8(0x01, res.reply[14]);
    /* our MAC, little endian */
    TEST_ASSERT_EQUAL_HEX8(0x56, res.reply[15]);
    TEST_ASSERT_EQUAL_HEX8(0x7C, res.reply[20]);
}

/* ---- rumble ---- */

void test_rumble_reported_on_change_only(void)
{
    uint8_t buf[10 + 8];
    size_t n = output01(buf, 0x00, NULL, 0);
    pro_handle_output(&pro, 0x01, buf, n, &in, 0, 0, &res);
    TEST_ASSERT_TRUE(res.rumble_changed); /* first sight always goes out */
    TEST_ASSERT_EQUAL_HEX8_ARRAY(&buf[1], res.rumble, 8);

    pro_handle_output(&pro, 0x01, buf, n, &in, 0, 0, &res);
    TEST_ASSERT_FALSE(res.rumble_changed);

    buf[3] ^= 0x10;
    pro_handle_output(&pro, 0x01, buf, n, &in, 0, 0, &res);
    TEST_ASSERT_TRUE(res.rumble_changed);

    pro_session_reset(&pro); /* a new connection reports the current rumble again */
    pro_handle_output(&pro, 0x01, buf, n, &in, 0, 0, &res);
    TEST_ASSERT_TRUE(res.rumble_changed);
}

void test_rumble_only_report_0x10(void)
{
    uint8_t buf[9] = {0x03, 0x80, 0x00, 0x40, 0x40, 0x80, 0x00, 0x40, 0x40};
    pro_handle_output(&pro, 0x10, buf, sizeof(buf), &in, 0, 0, &res);
    TEST_ASSERT_TRUE(res.rumble_changed);
    TEST_ASSERT_FALSE(res.has_reply);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(&buf[1], res.rumble, 8);
}

void test_short_or_foreign_reports_are_ignored(void)
{
    uint8_t buf[8] = {0};
    pro_handle_output(&pro, 0x01, buf, sizeof(buf), &in, 0, 0, &res);
    TEST_ASSERT_FALSE(res.has_reply);
    TEST_ASSERT_FALSE(res.rumble_changed);
    uint8_t big[20] = {0};
    pro_handle_output(&pro, 0x11, big, sizeof(big), &in, 0, 0, &res);
    TEST_ASSERT_FALSE(res.has_reply);
    TEST_ASSERT_EQUAL(-1, res.subcommand);
    /* output 0x01 with rumble but no subcommand byte: rumble only */
    pro_handle_output(&pro, 0x01, big, 9, &in, 0, 0, &res);
    TEST_ASSERT_FALSE(res.has_reply);
}

int main(void)
{
    UNITY_BEGIN();
    RUN_TEST(test_neutral_input);
    RUN_TEST(test_full_report_layout);
    RUN_TEST(test_full_report_zero_imu_until_enabled);
    RUN_TEST(test_report_imu_sample_order);
    RUN_TEST(test_report_gyro_scaled_when_interval_is_stretched);
    RUN_TEST(test_report_gyro_not_scaled_at_or_below_15ms);
    RUN_TEST(test_report_gyro_scaling_saturates_and_handles_negatives);
    RUN_TEST(test_report_neutral_imu_is_unchanged_by_scaling);
    RUN_TEST(test_elapsed_ms_is_real_time_since_last_send_capped);
    RUN_TEST(test_gyro_mode0_never_scales);
    RUN_TEST(test_gyro_mode1_scales_up_only_above_15ms);
    RUN_TEST(test_gyro_mode2_always_scales_both_ways);
    RUN_TEST(test_gyro_modes_never_touch_accel_and_neutral_stays_neutral);
    RUN_TEST(test_gyro_saturates_in_always_mode);
    RUN_TEST(test_device_info);
    RUN_TEST(test_reply_carries_current_input);
    RUN_TEST(test_shipment_and_other_plain_acks);
    RUN_TEST(test_unknown_subcommand_gets_generic_ack);
    RUN_TEST(test_trigger_times);
    RUN_TEST(test_nfc_ir_config_and_state);
    RUN_TEST(test_spi_read_reply_format);
    RUN_TEST(test_spi_read_size_is_clamped);
    RUN_TEST(test_spi_read_truncated_args_get_generic_ack);
    RUN_TEST(test_spi_write_is_refused);
    RUN_TEST(test_spi_serial_is_ascii);
    RUN_TEST(test_spi_device_type_and_color_flag);
    RUN_TEST(test_spi_stick_calibration_is_centered_and_passes_switch_sanity_check);
    RUN_TEST(test_spi_user_calibration_is_absent);
    RUN_TEST(test_spi_unmapped_reads_ff_and_oversize_is_clamped);
    RUN_TEST(test_spi_imu_calibration_scale_and_horizontal_offsets);
    RUN_TEST(test_input_mode_and_streaming_ready);
    RUN_TEST(test_streaming_ready_fallback_timeout);
    RUN_TEST(test_other_input_modes_do_not_start_streaming);
    RUN_TEST(test_player_lights_roundtrip);
    RUN_TEST(test_vibration_and_imu_flags);
    RUN_TEST(test_hci_disconnect_request);
    RUN_TEST(test_bluetooth_pairing_subcommand);
    RUN_TEST(test_rumble_reported_on_change_only);
    RUN_TEST(test_rumble_only_report_0x10);
    RUN_TEST(test_short_or_foreign_reports_are_ignored);
    return UNITY_END();
}
