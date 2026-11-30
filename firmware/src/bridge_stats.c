#include "bridge_stats.h"

#include <string.h>

void stats_reset(bridge_stats_t *s)
{
    memset(s, 0, sizeof(*s));
}

void stats_on_input(bridge_stats_t *s)
{
    s->inputs++;
}

void stats_on_accepted(bridge_stats_t *s)
{
    s->accepted++;
}

void stats_on_refused(bridge_stats_t *s)
{
    s->refused++;
}

void stats_on_wait(bridge_stats_t *s, uint32_t us)
{
    s->wait_n++;
    s->wait_sum_us += us;
    if (us > s->wait_max_us) {
        s->wait_max_us = us;
    }
}

void stats_on_done(bridge_stats_t *s, uint32_t us)
{
    s->done_n++;
    s->done_sum_us += us;
    if (us > s->done_max_us) {
        s->done_max_us = us;
    }
}

static uint16_t sat16(uint64_t v)
{
    return v > 0xFFFF ? 0xFFFF : (uint16_t)v;
}

static void put16(uint8_t *out, int field, uint16_t v)
{
    out[field * 2] = (uint8_t)(v & 0xFF);
    out[field * 2 + 1] = (uint8_t)(v >> 8);
}

void stats_pack(const bridge_stats_t *s, const stats_context_t *ctx, uint8_t out[STATS_PAYLOAD_LEN])
{
    put16(out, 0, sat16(s->accepted));
    put16(out, 1, sat16(s->refused));
    put16(out, 2, sat16(s->inputs));
    put16(out, 3, sat16(s->wait_n ? s->wait_sum_us / s->wait_n : 0));
    put16(out, 4, sat16(s->wait_max_us));
    put16(out, 5, sat16(s->done_n ? s->done_sum_us / s->done_n : 0));
    put16(out, 6, sat16(s->done_max_us));
    put16(out, 7, ctx->sniff_interval);
    put16(out, 8, ctx->min_gap_ms);
    put16(out, 9, ctx->send_mode);
    put16(out, 10, ctx->gyro_mode);
    put16(out, 11, ctx->allow_sniff);
    put16(out, 12, ctx->effective_gap_ms);
}

void txq_reset(txq_t *q)
{
    q->head = 0;
    q->count = 0;
}

void txq_push(txq_t *q, uint32_t t_us, bool is_stream)
{
    if (q->count == TXQ_CAP) {
        q->head = (uint8_t)((q->head + 1) % TXQ_CAP);
        q->count--;
    }
    unsigned slot = (q->head + q->count) % TXQ_CAP;
    q->t_us[slot] = t_us;
    q->is_stream[slot] = is_stream;
    q->count++;
}

bool txq_pop(txq_t *q, uint32_t *t_us, bool *is_stream)
{
    if (q->count == 0) {
        return false;
    }
    *t_us = q->t_us[q->head];
    *is_stream = q->is_stream[q->head];
    q->head = (uint8_t)((q->head + 1) % TXQ_CAP);
    q->count--;
    return true;
}

bool txq_unpush(txq_t *q)
{
    if (q->count == 0) {
        return false;
    }
    q->count--;
    return true;
}
