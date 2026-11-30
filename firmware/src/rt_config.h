/*
 * Run-time settings of PROTOCOL.md 0x13 CONFIG: defaults, ranges, validation. Pure C, no ESP-IDF
 * dependency (unit tested on the host). Storage (atomics, NVS) is in settings.c.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#define RTCFG_MIN_GAP_MIN 1
#define RTCFG_MIN_GAP_MAX 100
#define RTCFG_SEND_MODE_MAX 1
#define RTCFG_GYRO_MODE_MAX 2
#define RTCFG_ALLOW_SNIFF_MAX 1

/* Number of stored keys (0x01..0x04). */
#define RTCFG_KEY_COUNT 4

typedef struct {
    uint16_t min_gap_ms;
    uint8_t send_mode;  /* 0 fixed cadence, 1 on arrival */
    uint8_t gyro_mode;  /* 0 none, 1 only above 15 ms, 2 always */
    uint8_t allow_sniff;
} rtcfg_t;

typedef enum {
    RTCFG_REJECTED, /* unknown key or value out of range: nothing changed */
    RTCFG_SET,      /* one key changed */
    RTCFG_RESET,    /* every key back to its default */
} rtcfg_result_t;

/* The config.h defaults. */
void rtcfg_defaults(rtcfg_t *c);

/* True if value is in the range of key (keys 0x01..0x04). */
bool rtcfg_valid(uint8_t key, uint16_t value);

/* Apply one CONFIG frame. On RTCFG_REJECTED c is untouched. Key 0xFF ignores value. */
rtcfg_result_t rtcfg_apply(rtcfg_t *c, uint8_t key, uint16_t value);

/* Read one key (0x01..0x04). False for any other key. */
bool rtcfg_get(const rtcfg_t *c, uint8_t key, uint16_t *value);

/* Replace every field that is out of range by its default (values loaded from NVS). */
void rtcfg_sanitize(rtcfg_t *c);
