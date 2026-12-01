/*
 * UART0 link to the PC (PROTOCOL.md). Owns the UART driver, the RX task with the resyncing
 * frame parser, and the TX helpers (RUMBLE, STATUS, LOG, STATS, INFO). PING is answered with PONG here,
 * straight from the RX task.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"

typedef void (*link_input_cb_t)(const uint8_t payload[45]);
/* Called once after a read in which at least one INPUT frame was passed to the input callback. */
typedef void (*link_input_end_cb_t)(void);
typedef void (*link_command_cb_t)(uint8_t command);
typedef void (*link_config_cb_t)(uint8_t key, uint16_t value);

/* Start the RX task, which installs the UART driver (so its interrupt lands on the task's core)
 * and configures the receive latency. Callbacks run on the RX task. The input callback only
 * stores and time-stamps the frame; the input-end callback then wakes the consumer, after every
 * frame of that read was handled (a PING in the same read is answered first). */
esp_err_t link_init(link_input_cb_t on_input, link_input_end_cb_t on_input_end, link_command_cb_t on_command,
                    link_config_cb_t on_config);

/* Thread-safe frame send. Returns false if the UART refused the whole frame. */
bool link_send(uint8_t type, const uint8_t *payload, uint8_t len);

void link_send_rumble(const uint8_t rumble[8]);
/* RUMBLE with the neutral pattern 00 01 40 40 00 01 40 40 (motors off), PROTOCOL.md. */
void link_send_neutral_rumble(void);
void link_send_status(uint8_t state, uint8_t player_lights);
/* STATS frame, payload as built by stats_pack (PROTOCOL.md 0x23). */
void link_send_stats(const uint8_t payload[26]);

/* INFO frame (PROTOCOL.md 0x25, revision 2): version, board id, chip, Bluetooth address. Sent once at boot
 * and on COMMAND 0x03. The address is zero in a boot INFO of a first boot, until Bluetooth has created it. */
void link_send_info(void);

/* printf-style LOG frame, truncated to 120 characters. Safe from any task, not from an ISR. */
void link_logf(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
