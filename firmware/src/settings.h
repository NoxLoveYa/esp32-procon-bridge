/*
 * Run-time settings (PROTOCOL.md 0x13 CONFIG): lock-free reads from any task, writes from the
 * UART task, kept in NVS. Defaults, ranges and validation are in rt_config.c.
 *
 * Every field is its own 32-bit atomic: tasks on both cores read them with plain loads, and no
 * field depends on another, so no lock is needed.
 */
#pragma once

#include <stdint.h>

#include "rt_config.h"

/* Load the stored values (NVS must be initialised). Anything missing or out of range stays default. */
void settings_load(void);

/* Apply one CONFIG frame: validates, stores, marks the NVS copy for writing. */
rtcfg_result_t settings_apply(uint8_t key, uint16_t value);

/* Current values. */
uint32_t settings_min_gap_ms(void);
uint32_t settings_send_mode(void);
uint32_t settings_gyro_mode(void);
uint32_t settings_allow_sniff(void);
void settings_get(rtcfg_t *out);

/* Write what changed to NVS. Slow (flash): call from a low-priority task only. */
void settings_persist(void);
