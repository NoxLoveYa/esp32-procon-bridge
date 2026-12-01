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
#define PROTO_TYPE_INFO    0x25 /* revision 2 */

/* Protocol revision this firmware implements (PROTOCOL.md, Revision history). */
#define PROTO_REVISION 2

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
#define PROTO_CMD_REQUEST_INFO   0x03 /* revision 2: send an INFO frame now */

/* INFO 0x25 (PROTOCOL.md): payload is 20 + n + m bytes, see info.h */
#define PROTO_INFO_LAYOUT          1
#define PROTO_INFO_MAX_BOARD_ID    32
#define PROTO_INFO_MAX_BUILD_TAG   32
#define PROTO_INFO_MAX_LEN         (20 + PROTO_INFO_MAX_BOARD_ID + PROTO_INFO_MAX_BUILD_TAG)
#define PROTO_INFO_IMPL_C          1
#define PROTO_INFO_BUILD_DEBUG     0x01
#define PROTO_INFO_BUILD_DIRTY     0x02
#define PROTO_INFO_BUILD_MASK      (PROTO_INFO_BUILD_DEBUG | PROTO_INFO_BUILD_DIRTY)
#define PROTO_INFO_CAP_CLASSIC_HID 0x0001
#define PROTO_INFO_CAP_DEBUG_CMDS  0x0002
#define PROTO_INFO_CAP_STATUS_LED  0x0004
#define PROTO_INFO_CAP_MASK        (PROTO_INFO_CAP_CLASSIC_HID | PROTO_INFO_CAP_DEBUG_CMDS | PROTO_INFO_CAP_STATUS_LED)
#define PROTO_INFO_CHIP_ESP32      0

/* STATUS byte 0 */
#define PROTO_STATE_IDLE        0
#define PROTO_STATE_DISCOVER    1
#define PROTO_STATE_CONNECTING  2
#define PROTO_STATE_HANDSHAKE   3
#define PROTO_STATE_STREAMING   4

/* No valid INPUT for this long -> neutral report. */
#define PROTO_INPUT_TIMEOUT_MS 100
