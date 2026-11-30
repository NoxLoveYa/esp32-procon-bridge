/*
 * Per-second counters behind the STATS frame (PROTOCOL.md 0x23), and the queue that pairs each
 * 0x30 send call with its send-complete event. Pure C, no ESP-IDF dependency (unit tested on the
 * host). No locking here: the caller serialises access.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#define STATS_PAYLOAD_LEN 26

typedef struct {
    uint32_t accepted;      /* 0x30 reports the stack accepted */
    uint32_t refused;       /* 0x30 reports refused or congested */
    uint32_t inputs;        /* INPUT frames received */
    uint32_t wait_n;        /* INPUT frames carried by a report (the wait samples) */
    uint64_t wait_sum_us;
    uint32_t wait_max_us;
    uint32_t done_n;        /* send-complete samples */
    uint64_t done_sum_us;
    uint32_t done_max_us;
} bridge_stats_t;

/* Values of the current configuration and link, filled in by the caller at pack time. */
typedef struct {
    uint16_t sniff_interval; /* slots of 0.625 ms, 0 = active mode */
    uint16_t min_gap_ms;
    uint16_t send_mode;
    uint16_t gyro_mode;
    uint16_t allow_sniff;
    uint16_t effective_gap_ms; /* gap in use after congestion back-off (= min_gap_ms without back-off) */
} stats_context_t;

void stats_reset(bridge_stats_t *s);
void stats_on_input(bridge_stats_t *s);
void stats_on_accepted(bridge_stats_t *s);
void stats_on_refused(bridge_stats_t *s);
/* An INPUT frame waited this long (arrival to the send call of the report that carries it). */
void stats_on_wait(bridge_stats_t *s, uint32_t us);
/* A send took this long (send call to send-complete event). */
void stats_on_done(bridge_stats_t *s, uint32_t us);

/* Fill the 26-byte STATS payload (13 x u16 LE, each saturated at 65535). Averages are rounded
 * down, 0 when there were no samples. Does not reset s. */
void stats_pack(const bridge_stats_t *s, const stats_context_t *ctx, uint8_t out[STATS_PAYLOAD_LEN]);

/* ---- send-call timestamps, oldest first, paired with the send-complete events in order ----
 * The pairing is by order only (the stack gives no call id), so it is approximate: if an event is
 * ever lost or extra, later timings are matched to the wrong call until the queue is reset at the
 * next connection. Whether an event is a 0x30 report is NOT taken from the queue; the caller reads
 * it from the event's report id and uses the queued flag only to discard an obviously mismatched
 * timing sample. */

#define TXQ_CAP 16

typedef struct {
    uint32_t t_us[TXQ_CAP];
    bool is_stream[TXQ_CAP]; /* a 0x30 report (counted in STATS), not a 0x21 subcommand reply */
    uint8_t head;            /* index of the oldest entry */
    uint8_t count;
} txq_t;

void txq_reset(txq_t *q);
/* Remember a send call made at t_us. When full the oldest entry is dropped. */
void txq_push(txq_t *q, uint32_t t_us, bool is_stream);
/* Take the oldest entry. False when empty. */
bool txq_pop(txq_t *q, uint32_t *t_us, bool *is_stream);
/* Take back the newest entry (its send call failed, so no event will follow). False when empty. */
bool txq_unpush(txq_t *q);
