/*
 * INFO frame payload (PROTOCOL.md 0x25, protocol revision 2): which firmware is on the other end.
 * Pure packing, no ESP-IDF dependency (unit tested on the host). link.c fills the fields from the
 * running system and sends the frame.
 *
 * The Rust encoder in app/crates/procon-protocol/src/info.rs is the oracle: test_info.c checks the
 * example frames of PROTOCOL.md byte for byte.
 */
#pragma once

#include <stddef.h>
#include <stdint.h>

#include "protocol.h"

/* ---- What this build reports ---- */

/* Firmware version. main.c's FW_VERSION string must agree (it is read by app/scripts/stage-firmware.ps1
 * and printed in the boot LOG): change both together. */
#define INFO_FW_MAJOR 0
#define INFO_FW_MINOR 3
#define INFO_FW_PATCH 0

/* Board id, equal to the boards/<id> folder name. A build for another board overrides it with -D. */
#ifndef PROCON_BOARD_ID
#define PROCON_BOARD_ID "esp32-devkit"
#endif
/* Build tag: git short sha, optional "-dirty" (0..32 printable ASCII). Empty unless the build sets it,
 * for example -DPROCON_BUILD_TAG=\"8950b84\". */
#ifndef PROCON_BUILD_TAG
#define PROCON_BUILD_TAG ""
#endif
/* 1 when the tree the build was made from had uncommitted changes (sets build flag bit 1). */
#ifndef PROCON_BUILD_DIRTY
#define PROCON_BUILD_DIRTY 0
#endif

typedef struct {
    uint8_t implementation;  /* PROTO_INFO_IMPL_C */
    uint8_t version[3];      /* major, minor, patch */
    uint8_t build_flags;     /* PROTO_INFO_BUILD_* */
    uint16_t capabilities;   /* PROTO_INFO_CAP_* */
    uint8_t chip;            /* PROTO_INFO_CHIP_ESP32 */
    uint16_t chip_revision;  /* major * 100 + minor (v3.1 = 301), as esp_chip_info reports it */
    uint8_t bd_addr[6];      /* most significant byte first, as in the "bd addr" LOG line */
    const char *board_id;    /* 1..32 bytes of [a-z0-9-] */
    const char *build_tag;   /* 0..32 printable ASCII; NULL is the same as "" */
} info_t;

/* Write the INFO payload (20 + n + m bytes, at most PROTO_INFO_MAX_LEN) into out and return its length.
 * Returns 0 and writes nothing when the board id or build tag break the rules above, when a reserved
 * build-flag or capability bit is set, or when a pointer is NULL (build_tag excepted). */
size_t info_pack(const info_t *info, uint8_t *out);
