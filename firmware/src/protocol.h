/*
 * Constants of the PC <-> ESP32 serial protocol. The contract is ../../docs/PROTOCOL.md;
 * this header only mirrors it. Do not change values here without changing that file.
 */
#pragma once

#include <stdint.h>

#define PROTO_SYNC0 0xA5
#define PROTO_SYNC1 0x5A

/* PC -> ESP32 */
#define PROTO_TYPE_INPUT   0x10
#define PROTO_TYPE_COMMAND 0x11
#define PROTO_TYPE_PING    0x12
#define PROTO_TYPE_CONFIG  0x13
/* ESP32 -> PC */
#define PROTO_TYPE_RUMBLE  0x20
#define PROTO_TYPE_STATUS  0x21
#define PROTO_TYPE_LOG     0x22
#define PROTO_TYPE_STATS   0x23
#define PROTO_TYPE_PONG    0x24

#define PROTO_INPUT_LEN   45
#define PROTO_COMMAND_LEN 1
#define PROTO_PING_LEN    4
#define PROTO_CONFIG_LEN  3 /* key u8, value u16 LE */
#define PROTO_RUMBLE_LEN  8
#define PROTO_STATUS_LEN  2
#define PROTO_STATS_LEN   26
#define PROTO_PONG_LEN    8 /* PING token, then esp_timer_get_time() as u32 LE */

/* CONFIG keys */
#define PROTO_CFG_MIN_GAP    0x01
#define PROTO_CFG_SEND_MODE  0x02
#define PROTO_CFG_GYRO_MODE  0x03
#define PROTO_CFG_ALLOW_SNIFF 0x04
#define PROTO_CFG_RESET      0xFF

#define PROTO_CMD_FORGET         0x01
#define PROTO_CMD_REQUEST_STATUS 0x02

/* STATUS byte 0 */
#define PROTO_STATE_IDLE        0
#define PROTO_STATE_DISCOVER    1
#define PROTO_STATE_CONNECTING  2
#define PROTO_STATE_HANDSHAKE   3
#define PROTO_STATE_STREAMING   4

/* No valid INPUT for this long -> neutral report. */
#define PROTO_INPUT_TIMEOUT_MS 100
