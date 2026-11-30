#include "spi_image.h"

#include <string.h>

#include "config.h"

/* Only two regions hold data; everything else reads 0xFF. */
#define FACTORY_BASE 0x6000u
#define FACTORY_SIZE 0x100u
#define USER_BASE    0x8000u
#define USER_SIZE    0x40u

static uint8_t s_factory[FACTORY_SIZE];
static uint8_t s_user[USER_SIZE];

/* Pack two 12-bit values into three bytes (the Switch's stick/calibration packing). */
static void pack12(uint8_t *out, uint16_t a, uint16_t b)
{
    out[0] = (uint8_t)(a & 0xFF);
    out[1] = (uint8_t)(((a >> 8) & 0x0F) | ((b & 0x0F) << 4));
    out[2] = (uint8_t)((b >> 4) & 0xFF);
}

/*
 * Stick calibration, 9 bytes = 6 x 12-bit.
 * Left : xmax-delta, ymax-delta, xcenter, ycenter, xmin-delta, ymin-delta
 * Right: xcenter, ycenter, xmin-delta, ymin-delta, xmax-delta, ymax-delta
 * Center 0x800 matches the PC side (center 2048); deltas stay above the Switch's sanity
 * floor for a Pro Controller (>= 0x542, X max >= 0x4D5), otherwise it ignores the table.
 */
static void stick_cal(uint8_t *out, int left)
{
    const uint16_t c = PROCON_STICK_CENTER;
    const uint16_t d = PROCON_STICK_DELTA;
    if (left) {
        pack12(out + 0, d, d);
        pack12(out + 3, c, c);
        pack12(out + 6, d, d);
    } else {
        pack12(out + 0, c, c);
        pack12(out + 3, d, d);
        pack12(out + 6, d, d);
    }
}

/* Stick device parameters (dead zone, range ratio, ...): Pro Controller values. */
static const uint8_t k_stick_params[18] = {
    0x0F, 0x30, 0x61, 0x96, 0x30, 0xF3, 0xD4, 0x14, 0x54,
    0x41, 0x15, 0x54, 0xC7, 0x79, 0x9C, 0x33, 0x36, 0x63,
};

/* Factory 6-axis calibration at 0x6020: accel origin, accel scale, gyro origin, gyro scale.
 * Origins are 0 on purpose: the PC sends a gyro of exactly 0 at rest, and any nonzero gyro
 * origin makes the Switch subtract it (1.75-2.5 deg/s of drift). */
static const uint8_t k_imu_cal[24] = {
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, /* accel origin X Y Z */
    0x00, 0x40, 0x00, 0x40, 0x00, 0x40, /* accel scale  X Y Z: 0x4000 = 4096 LSB per G */
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, /* gyro origin  X Y Z */
    0x3B, 0x34, 0x3B, 0x34, 0x3B, 0x34, /* gyro scale   X Y Z: 0x343B = 13371/936 LSB per deg/s */
};

/* 6-axis horizontal offsets at 0x6080 for a Pro Controller. */
static const uint8_t k_imu_horiz[6] = {0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F};

static void put(uint32_t addr, const uint8_t *src, size_t n)
{
    memcpy(&s_factory[addr - FACTORY_BASE], src, n);
}

void spi_image_init(const uint8_t bd_addr[6])
{
    memset(s_factory, 0xFF, sizeof(s_factory));
    memset(s_user, 0xFF, sizeof(s_user)); /* 0x8010/0x801B/0x8026: no B2 A1 magic = no user calibration */

#if PROCON_SPI_SERIAL
    /* 0x6000: serial number, ASCII, NUL padded. "XAW1" + 8 digits seeded from the BD address.
     * (A first byte >= 0x80 means "no serial": the 0xFF fill above.) */
    uint32_t seed = ((uint32_t)bd_addr[3] << 16) | ((uint32_t)bd_addr[4] << 8) | bd_addr[5];
    uint32_t num = (seed * 2654435761u) % 100000000u;
    uint8_t serial[16] = {'X', 'A', 'W', '1'};
    for (int i = 11; i >= 4; i--) {
        serial[i] = (uint8_t)('0' + (num % 10));
        num /= 10;
    }
    put(0x6000, serial, sizeof(serial));
#endif

    s_factory[0x6012 - FACTORY_BASE] = 0x03; /* device type: Pro Controller */
    s_factory[0x6013 - FACTORY_BASE] = 0xA0;
    s_factory[0x601B - FACTORY_BASE] = 0x01; /* colors in SPI are valid */

    put(0x6020, k_imu_cal, sizeof(k_imu_cal));

    /* 0x603D: left stick cal, right stick cal, spacer, body color, button color, grips. */
    uint8_t cal[9];
    stick_cal(cal, 1);
    put(0x603D, cal, 9);
    stick_cal(cal, 0);
    put(0x6046, cal, 9);
    s_factory[0x604F - FACTORY_BASE] = 0xFF;
    const uint8_t body[3] = {PROCON_BODY_RGB};
    const uint8_t buttons[3] = {PROCON_BUTTONS_RGB};
    const uint8_t grip[3] = {PROCON_GRIP_RGB};
    put(0x6050, body, 3);
    put(0x6053, buttons, 3);
    put(0x6056, grip, 3);
    put(0x6059, grip, 3);

    put(0x6080, k_imu_horiz, sizeof(k_imu_horiz));
    put(0x6086, k_stick_params, sizeof(k_stick_params));
    put(0x6098, k_stick_params, sizeof(k_stick_params));
}

static uint8_t byte_at(uint32_t addr)
{
    if (addr >= FACTORY_BASE && addr < FACTORY_BASE + FACTORY_SIZE) {
        return s_factory[addr - FACTORY_BASE];
    }
    if (addr >= USER_BASE && addr < USER_BASE + USER_SIZE) {
        return s_user[addr - USER_BASE];
    }
    return 0xFF;
}

void spi_image_read(uint32_t addr, uint8_t len, uint8_t *out)
{
    if (len > SPI_READ_MAX) {
        len = SPI_READ_MAX;
    }
    for (uint8_t i = 0; i < len; i++) {
        out[i] = byte_at(addr + i);
    }
}
