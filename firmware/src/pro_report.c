#include "pro_report.h"

#include <string.h>

#include "config.h"
#include "spi_image.h"

/* Resting IMU sample (accel XYZ, gyro XYZ), PROTOCOL.md "IMU convention": a controller lying
 * flat with the 9.67 deg mounting tilt reads accel (-688, 0, 4038), gyro 0. Same 3 times. */
#define NEUTRAL_IMU_SAMPLE 0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
static const uint8_t k_neutral_imu[36] = {
    NEUTRAL_IMU_SAMPLE, NEUTRAL_IMU_SAMPLE, NEUTRAL_IMU_SAMPLE,
};

#define IMU_SAMPLES 3
#define IMU_SAMPLE_LEN 12 /* accel X Y Z, gyro X Y Z, int16 LE */
#define IMU_GYRO_OFFSET 6

/* Replies sit at fixed offsets of the 48-byte body. */
enum { R_ACK = 12, R_SUB = 13, R_DATA = 14 };

void pro_init(pro_t *p, const uint8_t bd_addr[6])
{
    memset(p, 0, sizeof(*p));
    memcpy(p->bd_addr, bd_addr, 6);
    spi_image_init(bd_addr);
}

void pro_session_reset(pro_t *p)
{
    p->mode = 0;
    p->mode_set_ms = 0;
    p->player_lights = 0;
    p->lights_set = false;
    p->imu_enabled = false;
    p->vibration_enabled = false;
    p->rumble_valid = false;
    memset(p->rumble, 0, sizeof(p->rumble));
}

void pro_input_neutral(pro_input_t *in)
{
    memset(in, 0, sizeof(*in));
    /* Stick centered: x = y = 2048 packs to 00 08 80. */
    in->lstick[1] = 0x08;
    in->lstick[2] = 0x80;
    in->rstick[1] = 0x08;
    in->rstick[2] = 0x80;
    memcpy(in->imu, k_neutral_imu, sizeof(k_neutral_imu));
}

static void fill_prefix(const pro_input_t *in, uint8_t timer, uint8_t *out)
{
    out[0] = timer;
    out[1] = PROCON_BATTERY_BYTE;
    memcpy(&out[2], in->buttons, 3);
    memcpy(&out[5], in->lstick, 3);
    memcpy(&out[8], in->rstick, 3);
    out[11] = PROCON_VIBRATOR_BYTE;
}

/* Multiply a little-endian int16 at v by num/den, rounded to nearest, saturated. */
static void scale_i16(uint8_t *v, uint32_t num, uint32_t den)
{
    int32_t x = (int16_t)(uint16_t)(v[0] | (v[1] << 8));
    int64_t s = (int64_t)x * (int64_t)num;
    s = (s + (s >= 0 ? (int64_t)den / 2 : -(int64_t)den / 2)) / (int64_t)den;
    if (s > 32767) {
        s = 32767;
    } else if (s < -32768) {
        s = -32768;
    }
    v[0] = (uint8_t)((uint16_t)s & 0xFF);
    v[1] = (uint8_t)(((uint16_t)s >> 8) & 0xFF);
}

void pro_build_full(const pro_t *p, const pro_input_t *in, uint8_t timer, uint32_t elapsed_us,
                    uint8_t gyro_mode, uint8_t out[PRO_REPORT_LEN])
{
    fill_prefix(in, timer, out);
    if (!p->imu_enabled) {
        memset(&out[12], 0, sizeof(in->imu));
        return;
    }
    /* The Switch integrates every report as PROCON_IMU_REPORT_MS of motion, whatever the real time
     * between reports was: a report that stands for a longer or shorter time needs a gyro larger
     * or smaller in proportion. Accel is not integrated, so it is never scaled. */
    const uint32_t report_us = PROCON_IMU_REPORT_MS * 1000u;
    bool scale = (gyro_mode == PRO_GYRO_ALWAYS) || (gyro_mode == PRO_GYRO_OVER && elapsed_us > report_us);
    for (int i = 0; i < IMU_SAMPLES; i++) {
        int src = PROCON_IMU_NEWEST_FIRST ? IMU_SAMPLES - 1 - i : i;
        uint8_t *dst = &out[12 + i * IMU_SAMPLE_LEN];
        memcpy(dst, &in->imu[src * IMU_SAMPLE_LEN], IMU_SAMPLE_LEN);
        if (scale) {
            for (int axis = 0; axis < 3; axis++) {
                scale_i16(&dst[IMU_GYRO_OFFSET + axis * 2], elapsed_us, report_us);
            }
        }
    }
}

uint32_t pro_elapsed_us(uint32_t now_us, uint32_t last_sent_us, uint32_t nominal_us)
{
    if (last_sent_us == 0) {
        return nominal_us;
    }
    uint32_t d = now_us - last_sent_us;
    if ((int32_t)d < 0) {
        return nominal_us;
    }
    uint32_t cap = PROCON_IMU_ELAPSED_MAX_MS * 1000u;
    return d > cap ? cap : d;
}

static void ack(uint8_t *r, uint8_t ack_byte, uint8_t sub)
{
    r[R_ACK] = ack_byte;
    r[R_SUB] = sub;
}

/* Unused subcommands: ACK 0x80, then 0x03 (dekuNukem subcommand notes). */
static void ack_generic(uint8_t *r, uint8_t sub)
{
    ack(r, 0x80, sub);
    r[R_DATA] = 0x03;
}

static void handle_subcommand(pro_t *p, uint8_t sub, const uint8_t *arg, size_t nargs,
                              uint32_t now_ms, pro_result_t *res)
{
    uint8_t *r = res->reply;
    uint8_t a0 = nargs >= 1 ? arg[0] : 0;

    switch (sub) {
    case 0x01: /* Bluetooth manual pairing (USB flow; best effort) */
        if (a0 == 0x01) {
            ack(r, 0x81, sub);
            r[R_DATA] = 0x01;
            for (int i = 0; i < 6; i++) {
                r[R_DATA + 1 + i] = p->bd_addr[5 - i]; /* little endian */
            }
        } else if (a0 == 0x02) {
            ack(r, 0x81, sub);
            r[R_DATA] = 0x02;
            memset(&r[R_DATA + 1], 0xAA, 16); /* LTK xor 0xAA; we hold no LTK of our own */
        } else if (a0 == 0x03) {
            ack(r, 0x80, sub);
            r[R_DATA] = 0x03;
        } else {
            ack_generic(r, sub);
        }
        break;
    case 0x02: /* device info */
        ack(r, 0x82, sub);
        r[R_DATA + 0] = 0x03; /* firmware 3.72 */
        r[R_DATA + 1] = 0x48;
        r[R_DATA + 2] = 0x03; /* Pro Controller */
        r[R_DATA + 3] = 0x02;
        memcpy(&r[R_DATA + 4], p->bd_addr, 6);
        r[R_DATA + 10] = 0x01;
        r[R_DATA + 11] = 0x01; /* use the colors stored in SPI */
        break;
    case 0x03: /* input report mode */
        ack(r, 0x80, sub);
        p->mode = a0;
        p->mode_set_ms = now_ms;
        break;
    case 0x04: /* trigger button elapsed time: 7 x uint16 LE, all zero */
        ack(r, 0x83, sub);
        break;
    case 0x06: /* HCI state: 0 = disconnect */
        ack(r, 0x80, sub);
        if (nargs >= 1 && a0 == 0x00) {
            res->request_disconnect = true;
        }
        break;
    case 0x07: /* reset pairing info */
    case 0x08: /* shipment low power state */
    case 0x20: /* reset NFC/IR MCU */
    case 0x22: /* NFC/IR MCU state */
    case 0x28:
    case 0x38: /* home light */
    case 0x41: /* IMU sensitivity */
    case 0x42: /* IMU register write */
    case 0x51:
        ack(r, 0x80, sub);
        break;
    case 0x10: /* SPI flash read */
        if (nargs >= 5) {
            uint32_t addr = (uint32_t)arg[0] | ((uint32_t)arg[1] << 8) | ((uint32_t)arg[2] << 16) |
                            ((uint32_t)arg[3] << 24);
            uint8_t size = arg[4] > SPI_READ_MAX ? SPI_READ_MAX : arg[4];
            ack(r, 0x90, sub);
            memcpy(&r[R_DATA], arg, 4);
            r[R_DATA + 4] = size;
            spi_image_read(addr, size, &r[R_DATA + 5]);
        } else {
            ack_generic(r, sub);
        }
        break;
    case 0x11: /* SPI write, sector erase: refuse, flash is write protected */
    case 0x12:
        ack(r, 0x80, sub);
        r[R_DATA] = 0x01;
        break;
    case 0x21: /* NFC/IR MCU configuration: report "MCU not initialised" */
        ack(r, 0xA0, sub);
        r[R_DATA + 0] = 0x01;
        r[R_DATA + 1] = 0x00;
        r[R_DATA + 2] = 0xFF;
        r[R_DATA + 3] = 0x00;
        r[R_DATA + 4] = 0x08;
        r[R_DATA + 5] = 0x00;
        r[R_DATA + 6] = 0x1B;
        r[R_DATA + 7] = 0x01;
        r[PRO_REPORT_LEN - 1] = 0xC8;
        break;
    case 0x24:
    case 0x25:
        ack(r, 0x80, sub);
        r[R_DATA] = 0x00;
        break;
    case 0x29:
        ack(r, 0xA8, sub);
        break;
    case 0x2B:
        ack(r, 0xA9, sub);
        break;
    case 0x30: /* player lights */
        ack(r, 0x80, sub);
        if (a0 != p->player_lights) {
            res->lights_changed = true;
        }
        p->player_lights = a0;
        if (a0 != 0) {
            p->lights_set = true;
        }
        break;
    case 0x31:
        ack(r, 0xB0, sub);
        r[R_DATA] = p->player_lights;
        break;
    case 0x40: /* enable IMU */
        ack(r, 0x80, sub);
        p->imu_enabled = a0 != 0;
        break;
    case 0x43: /* IMU register read: echo start and count, zeros */
        ack(r, 0xC0, sub);
        r[R_DATA] = a0;
        r[R_DATA + 1] = nargs >= 2 ? (arg[1] > 0x20 ? 0x20 : arg[1]) : 0;
        break;
    case 0x48: /* enable vibration */
        ack(r, 0x80, sub);
        p->vibration_enabled = a0 != 0;
        break;
    case 0x50: /* regulated voltage: 0x0640 = 1600 -> about 4.0 V, "full" */
        ack(r, 0xD0, sub);
        r[R_DATA] = 0x40;
        r[R_DATA + 1] = 0x06;
        break;
    case 0x52: /* GPIO read */
        ack(r, 0xD1, sub);
        r[R_DATA] = 0x14;
        break;
    default: /* 0x00 and everything unknown */
        ack_generic(r, sub);
        break;
    }
}

void pro_handle_output(pro_t *p, uint8_t report_id, const uint8_t *data, size_t len,
                       const pro_input_t *in, uint8_t timer, uint32_t now_ms, pro_result_t *res)
{
    memset(res, 0, sizeof(*res));
    res->subcommand = -1;

    if ((report_id != 0x01 && report_id != 0x10) || len < 9) {
        return;
    }

    /* Rumble: bytes 1..8, forwarded only when they change. */
    const uint8_t *rumble = &data[1];
    if (!p->rumble_valid || memcmp(p->rumble, rumble, sizeof(p->rumble)) != 0) {
        memcpy(p->rumble, rumble, sizeof(p->rumble));
        p->rumble_valid = true;
        res->rumble_changed = true;
        memcpy(res->rumble, rumble, sizeof(res->rumble));
    }

    if (report_id != 0x01 || len < 10) {
        return;
    }

    uint8_t sub = data[9];
    res->subcommand = sub;
    res->has_reply = true;
    res->reply_id = 0x21;
    fill_prefix(in, timer, res->reply);
    handle_subcommand(p, sub, &data[10], len - 10, now_ms, res);
}

bool pro_streaming_ready(const pro_t *p, uint32_t now_ms)
{
    if (p->mode != 0x30) {
        return false;
    }
    return p->lights_set || (uint32_t)(now_ms - p->mode_set_ms) >= PROCON_HANDSHAKE_MAX_MS;
}
