#include "frame_parser.h"

#include <string.h>

#include "crc8.h"
#include "protocol.h"

typedef enum { EVAL_NEED_MORE, EVAL_GOOD, EVAL_BAD_GARBAGE, EVAL_BAD_HEADER, EVAL_BAD_CRC } eval_t;

/* Expected payload length for a type the ESP32 accepts; -1 for any other type. */
static int expected_len(uint8_t type)
{
    switch (type) {
    case PROTO_TYPE_INPUT:
        return PROTO_INPUT_LEN;
    case PROTO_TYPE_COMMAND:
        return PROTO_COMMAND_LEN;
    case PROTO_TYPE_PING:
        return PROTO_PING_LEN;
    case PROTO_TYPE_CONFIG:
        return PROTO_CONFIG_LEN;
    default:
        return -1;
    }
}

static eval_t evaluate(const frame_parser_t *p)
{
    if (p->n >= 1 && p->buf[0] != PROTO_SYNC0) {
        return EVAL_BAD_GARBAGE;
    }
    if (p->n >= 2 && p->buf[1] != PROTO_SYNC1) {
        /* A5 followed by something else: only the first byte is garbage. */
        return EVAL_BAD_GARBAGE;
    }
    if (p->n >= 3 && expected_len(p->buf[2]) < 0) {
        return EVAL_BAD_HEADER;
    }
    if (p->n >= 4 && p->buf[3] != expected_len(p->buf[2])) {
        return EVAL_BAD_HEADER;
    }
    if (p->n < FRAME_HEADER_LEN) {
        return EVAL_NEED_MORE;
    }
    uint16_t total = (uint16_t)(FRAME_HEADER_LEN + p->buf[3] + 1);
    if (p->n < total) {
        return EVAL_NEED_MORE;
    }
    uint8_t crc = crc8_update(0, &p->buf[2], (size_t)p->buf[3] + 2);
    return crc == p->buf[total - 1] ? EVAL_GOOD : EVAL_BAD_CRC;
}

/* Drop the first count bytes and keep the rest. */
static void drop(frame_parser_t *p, uint16_t count)
{
    p->n = (uint16_t)(p->n - count);
    memmove(p->buf, p->buf + count, p->n);
}

static void drop_first(frame_parser_t *p)
{
    drop(p, 1);
}

static void settle(frame_parser_t *p)
{
    for (;;) {
        switch (evaluate(p)) {
        case EVAL_NEED_MORE:
            return;
        case EVAL_GOOD: {
            /* After a resync the buffer can hold more than this frame: keep what follows. */
            uint16_t total = (uint16_t)(FRAME_HEADER_LEN + p->buf[3] + 1);
            p->stats.good++;
            if (p->cb) {
                p->cb(p->buf[2], &p->buf[FRAME_HEADER_LEN], p->buf[3], p->user);
            }
            drop(p, total);
            break;
        }
        case EVAL_BAD_GARBAGE:
            p->stats.garbage++;
            drop_first(p);
            break;
        case EVAL_BAD_HEADER:
            p->stats.bad_header++;
            drop_first(p);
            break;
        case EVAL_BAD_CRC:
            p->stats.bad_crc++;
            drop_first(p);
            break;
        }
        if (p->n == 0) {
            return;
        }
    }
}

void frame_parser_init(frame_parser_t *p, frame_cb_t cb, void *user)
{
    memset(p, 0, sizeof(*p));
    p->cb = cb;
    p->user = user;
}

void frame_parser_feed(frame_parser_t *p, const uint8_t *data, size_t len, uint32_t now_ms)
{
    for (size_t i = 0; i < len; i++) {
        p->buf[p->n++] = data[i];
        p->last_byte_ms = now_ms;
        settle(p);
    }
}

void frame_parser_tick(frame_parser_t *p, uint32_t now_ms)
{
    if (p->n > 0 && (uint32_t)(now_ms - p->last_byte_ms) > FRAME_STALL_MS) {
        p->stats.stalled++;
        p->n = 0;
    }
}

size_t frame_encode(uint8_t type, const uint8_t *payload, uint8_t len, uint8_t *out)
{
    out[0] = PROTO_SYNC0;
    out[1] = PROTO_SYNC1;
    out[2] = type;
    out[3] = len;
    if (len) {
        memcpy(&out[FRAME_HEADER_LEN], payload, len);
    }
    out[FRAME_HEADER_LEN + len] = crc8_update(0, &out[2], (size_t)len + 2);
    return (size_t)FRAME_HEADER_LEN + len + 1;
}
