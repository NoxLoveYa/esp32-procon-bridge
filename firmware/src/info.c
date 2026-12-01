#include "info.h"

#include <stdbool.h>
#include <string.h>

/* Length of s if it is a valid board id (1..32 of [a-z0-9-]), else 0. */
static size_t board_id_len(const char *s)
{
    size_t n = 0;
    for (; s[n] != '\0'; n++) {
        char c = s[n];
        bool ok = (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-';
        if (!ok || n >= PROTO_INFO_MAX_BOARD_ID) {
            return 0;
        }
    }
    return n;
}

/* Length of s if it is a valid build tag (0..32 printable ASCII), or (size_t)-1 when it is not. */
static size_t build_tag_len(const char *s)
{
    size_t n = 0;
    for (; s[n] != '\0'; n++) {
        if ((uint8_t)s[n] < 0x20 || (uint8_t)s[n] > 0x7E || n >= PROTO_INFO_MAX_BUILD_TAG) {
            return (size_t)-1;
        }
    }
    return n;
}

size_t info_pack(const info_t *info, uint8_t *out)
{
    if (!info || !out || !info->board_id) {
        return 0;
    }
    const char *tag = info->build_tag ? info->build_tag : "";
    size_t n = board_id_len(info->board_id);
    size_t m = build_tag_len(tag);
    if (n == 0 || m == (size_t)-1) {
        return 0;
    }
    if ((info->build_flags & ~PROTO_INFO_BUILD_MASK) != 0 || (info->capabilities & ~PROTO_INFO_CAP_MASK) != 0) {
        return 0;
    }

    out[0] = PROTO_INFO_LAYOUT;
    out[1] = info->implementation;
    out[2] = info->version[0];
    out[3] = info->version[1];
    out[4] = info->version[2];
    out[5] = info->build_flags;
    out[6] = (uint8_t)info->capabilities;
    out[7] = (uint8_t)(info->capabilities >> 8);
    out[8] = PROTO_REVISION;
    out[9] = info->chip;
    out[10] = (uint8_t)info->chip_revision;
    out[11] = (uint8_t)(info->chip_revision >> 8);
    memcpy(&out[12], info->bd_addr, 6);
    out[18] = (uint8_t)n;
    memcpy(&out[19], info->board_id, n);
    out[19 + n] = (uint8_t)m;
    memcpy(&out[20 + n], tag, m);
    return 20 + n + m;
}
