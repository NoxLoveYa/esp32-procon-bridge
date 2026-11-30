/*
 * Resynchronising frame parser for the PC -> ESP32 direction, plus the frame encoder
 * for ESP32 -> PC. Pure C, no ESP-IDF dependency (unit tested on the host).
 *
 * Frame: A5 5A type len payload[len] crc8(type,len,payload)
 *
 * The parser holds every byte since the last sync candidate. When a candidate turns out
 * bad (unknown type, wrong length for a known type, bad CRC) it drops only the first byte
 * and re-examines the rest, so a real frame hidden behind a false 0xA5 0x5A inside garbage
 * is still found.
 */
#pragma once

#include <stddef.h>
#include <stdint.h>

#define FRAME_MAX_PAYLOAD 255
#define FRAME_HEADER_LEN  4                                  /* A5 5A type len */
#define FRAME_MAX_LEN     (FRAME_HEADER_LEN + FRAME_MAX_PAYLOAD + 1)

/* A partial frame that stalls for longer than this is discarded. */
#define FRAME_STALL_MS 50

typedef void (*frame_cb_t)(uint8_t type, const uint8_t *payload, uint8_t len, void *user);

typedef struct {
    uint32_t good;         /* frames delivered */
    uint32_t bad_crc;      /* sync + known type + right length, CRC mismatch */
    uint32_t bad_header;   /* sync, but unknown type or wrong length for the type */
    uint32_t garbage;      /* bytes skipped outside any frame candidate */
    uint32_t stalled;      /* partial frames dropped by the stall timer */
} frame_stats_t;

typedef struct {
    uint8_t buf[FRAME_MAX_LEN];
    uint16_t n;
    uint32_t last_byte_ms;
    frame_cb_t cb;
    void *user;
    frame_stats_t stats;
} frame_parser_t;

void frame_parser_init(frame_parser_t *p, frame_cb_t cb, void *user);

/* Feed received bytes. now_ms is any monotonic millisecond clock. */
void frame_parser_feed(frame_parser_t *p, const uint8_t *data, size_t len, uint32_t now_ms);

/* Call periodically; drops a stalled partial frame. */
void frame_parser_tick(frame_parser_t *p, uint32_t now_ms);

/* Encode a frame into out (at least FRAME_MAX_LEN bytes). Returns the frame length. */
size_t frame_encode(uint8_t type, const uint8_t *payload, uint8_t len, uint8_t *out);
