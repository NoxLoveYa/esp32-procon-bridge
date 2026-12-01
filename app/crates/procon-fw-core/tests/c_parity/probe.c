/*
 * Thin wrappers around the pure C modules of firmware/src, for the differential tests of
 * procon-fw-core (feature c-parity). Plain integers and byte buffers only: the Rust side never
 * mirrors a C struct layout. Several modules keep their state in globals (the SPI image, the
 * session of pro_report, the parser, the queue, the watchdog), so the Rust side serialises every
 * call with one lock.
 *
 * Compiled with the C firmware's own headers: a change of a default in config.h shows up in
 * c_defaults() and fails the "defaults" comparison.
 */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include "bridge_stats.h"
#include "config.h"
#include "crc8.h"
#include "frame_parser.h"
#include "info.h"
#include "link_watch.h"
#include "pace.h"
#include "pro_report.h"
#include "protocol.h"
#include "rt_config.h"
#include "spi_image.h"

/* ---- defaults ---- */

/* Fills out (at least 64 entries) and returns the count. Same order as `defaults` in
 * tests/common/mod.rs. */
size_t c_defaults(uint32_t *out)
{
    size_t n = 0;
    out[n++] = PROCON_CFG_MIN_GAP_MS;
    out[n++] = PROCON_CFG_SEND_MODE;
    out[n++] = PROCON_CFG_GYRO_MODE;
    out[n++] = PROCON_CFG_ALLOW_SNIFF;
    out[n++] = PROCON_BATTERY_BYTE;
    out[n++] = PROCON_SPI_SERIAL;
    out[n++] = PROCON_IMU_REPORT_MS;
    out[n++] = PROCON_IMU_ELAPSED_MAX_MS;
    out[n++] = PROCON_IMU_NEWEST_FIRST;
    out[n++] = PROCON_HANDSHAKE_INTERVAL_MS;
    out[n++] = PROCON_FIRST_REPORT_DELAY_MS;
    out[n++] = PROCON_SEND_BACKOFF_MS;
    out[n++] = PROCON_SNIFF_PAUSE_MS;
    out[n++] = PROCON_KEEPALIVE_MS;
    out[n++] = PROCON_GAP_MAX_MS;
    out[n++] = PROCON_GAP_BACKOFF_WINDOW_MS;
    out[n++] = PROCON_GAP_RECOVER_MS;
    out[n++] = PROCON_HANDSHAKE_MAX_MS;
    out[n++] = PROCON_ALIGN_TO_ARRIVAL;
    out[n++] = PROCON_ALIGN_MIN_AGE_US;
    out[n++] = PROCON_ALIGN_MAX_DEFER_US;
    out[n++] = PROCON_ALIGN_SETTLE_US;
    out[n++] = PROCON_WATCH_REPAIR_MS;
    out[n++] = PROCON_WATCH_DISCONNECT_MS;
    out[n++] = PROCON_WATCH_RESTART_MS;
    out[n++] = PROCON_TASK_CORE;
    out[n++] = PROCON_SEND_TASK_PRIO;
    out[n++] = PROCON_RX_TASK_PRIO;
    out[n++] = PROCON_UART_RX_FULL_THRESH;
    out[n++] = PROCON_UART_RX_TIMEOUT_SYMBOLS;
    out[n++] = PROCON_LINK_POLICY_DEFAULT;
    out[n++] = PROCON_LINK_POLICY_NO_SNIFF;
    out[n++] = PROCON_COD_VALUE;
    out[n++] = PROCON_USB_VID;
    out[n++] = PROCON_USB_PID;
    out[n++] = PROCON_STICK_CENTER;
    out[n++] = PROCON_STICK_DELTA;
    out[n++] = PROCON_VIBRATOR_BYTE;
    out[n++] = (uint32_t)(0x7C) << 16 | (uint32_t)(0xBB) << 8 | 0x8A; /* PROCON_OUI */
    out[n++] = PROTO_INPUT_TIMEOUT_MS;
    out[n++] = LINK_WATCH_MIN_REPORTS;
    out[n++] = SPI_READ_MAX;
    out[n++] = TXQ_CAP;
    return n;
}

/* ---- neutral input ---- */

void c_neutral_input(uint8_t out45[45])
{
    pro_input_t in;
    pro_input_neutral(&in);
    memcpy(out45, &in, sizeof(in));
}

/* ---- crc8 ---- */

uint8_t c_crc8(const uint8_t *data, size_t len)
{
    return crc8_update(0, data, len);
}

/* ---- rt_config ---- */

/* in: gap, mode, gyro, sniff, key, value. out (8): result, gap, mode, gyro, sniff, valid, get_ok, get_val. */
void c_rtcfg_apply(const uint32_t in[6], uint32_t out[8])
{
    rtcfg_t c;
    c.min_gap_ms = (uint16_t)in[0];
    c.send_mode = (uint8_t)in[1];
    c.gyro_mode = (uint8_t)in[2];
    c.allow_sniff = (uint8_t)in[3];
    uint8_t key = (uint8_t)in[4];
    uint16_t value = (uint16_t)in[5];
    out[5] = rtcfg_valid(key, value) ? 1 : 0;
    out[0] = (uint32_t)rtcfg_apply(&c, key, value);
    out[1] = c.min_gap_ms;
    out[2] = c.send_mode;
    out[3] = c.gyro_mode;
    out[4] = c.allow_sniff;
    uint16_t v = 0xFFFF;
    out[6] = rtcfg_get(&c, key, &v) ? 1 : 0;
    out[7] = v;
}

void c_rtcfg_sanitize(const uint32_t in[4], uint32_t out[4])
{
    rtcfg_t c;
    c.min_gap_ms = (uint16_t)in[0];
    c.send_mode = (uint8_t)in[1];
    c.gyro_mode = (uint8_t)in[2];
    c.allow_sniff = (uint8_t)in[3];
    rtcfg_sanitize(&c);
    out[0] = c.min_gap_ms;
    out[1] = c.send_mode;
    out[2] = c.gyro_mode;
    out[3] = c.allow_sniff;
}

/* ---- pro_report ---- */

static pro_t g_pro;

/* One full report. bd_addr only seeds the (here unused) SPI image. */
void c_build_full(const uint8_t in45[45], uint8_t timer, uint32_t elapsed_us, uint8_t gyro_mode, int imu_enabled,
                  uint8_t out[PRO_REPORT_LEN])
{
    static const uint8_t addr[6] = {0x7C, 0xBB, 0x8A, 0x12, 0x34, 0x56};
    pro_t p;
    pro_init(&p, addr);
    pro_session_reset(&p);
    p.imu_enabled = imu_enabled != 0;
    pro_input_t input;
    memcpy(&input, in45, sizeof(input));
    pro_build_full(&p, &input, timer, elapsed_us, gyro_mode, out);
}

uint32_t c_elapsed_us(uint32_t now_us, uint32_t last_sent_us, uint32_t nominal_us)
{
    return pro_elapsed_us(now_us, last_sent_us, nominal_us);
}

void c_session_init(const uint8_t addr[6])
{
    pro_init(&g_pro, addr);
    pro_session_reset(&g_pro);
}

void c_session_reset(void)
{
    pro_session_reset(&g_pro);
}

/* out (17 values + 2 byte arrays): see Obs layout in tests/common/mod.rs (`report_session`). */
void c_session_step(uint8_t report_id, const uint8_t *data, size_t len, const uint8_t in45[45], uint8_t timer,
                    uint32_t now_ms, uint32_t ints[15], uint8_t reply[PRO_REPORT_LEN], uint8_t rumble[8])
{
    pro_input_t input;
    memcpy(&input, in45, sizeof(input));
    pro_result_t res;
    pro_handle_output(&g_pro, report_id, data, len, &input, timer, now_ms, &res);
    ints[0] = res.has_reply;
    ints[1] = res.reply_id;
    ints[2] = res.rumble_changed;
    ints[3] = res.lights_changed;
    ints[4] = res.request_disconnect;
    ints[5] = (uint32_t)res.subcommand; /* -1 wraps; the Rust side reads it as i32 */
    ints[6] = g_pro.mode;
    ints[7] = g_pro.mode_set_ms;
    ints[8] = g_pro.player_lights;
    ints[9] = g_pro.lights_set;
    ints[10] = g_pro.imu_enabled;
    ints[11] = g_pro.vibration_enabled;
    ints[12] = g_pro.rumble_valid;
    ints[13] = pro_streaming_ready(&g_pro, now_ms);
    ints[14] = pro_streaming_ready(&g_pro, now_ms + 2000u);
    memcpy(reply, res.reply, PRO_REPORT_LEN);
    memcpy(rumble, res.rumble, 8);
}

/* ---- spi_image (initialised by c_session_init through pro_init) ---- */

void c_spi_read(uint32_t addr, uint8_t len, uint8_t *out)
{
    spi_image_read(addr, len, out);
}

/* ---- bridge_stats ---- */

/* in (15): accepted, refused, inputs, wait_n, wait_sum, wait_max, done_n, done_sum, done_max,
 * sniff, gap, mode, gyro, allow, eff. The 64-bit sums arrive as two 32-bit halves each: see the
 * Rust wrapper. */
void c_stats_pack(uint32_t accepted, uint32_t refused, uint32_t inputs, uint32_t wait_n, uint64_t wait_sum,
                  uint32_t wait_max, uint32_t done_n, uint64_t done_sum, uint32_t done_max, const uint32_t ctx[6],
                  uint8_t out[STATS_PAYLOAD_LEN])
{
    bridge_stats_t s;
    s.accepted = accepted;
    s.refused = refused;
    s.inputs = inputs;
    s.wait_n = wait_n;
    s.wait_sum_us = wait_sum;
    s.wait_max_us = wait_max;
    s.done_n = done_n;
    s.done_sum_us = done_sum;
    s.done_max_us = done_max;
    stats_context_t c;
    c.sniff_interval = (uint16_t)ctx[0];
    c.min_gap_ms = (uint16_t)ctx[1];
    c.send_mode = (uint16_t)ctx[2];
    c.gyro_mode = (uint16_t)ctx[3];
    c.allow_sniff = (uint16_t)ctx[4];
    c.effective_gap_ms = (uint16_t)ctx[5];
    stats_pack(&s, &c, out);
}

static txq_t g_txq;

void c_txq_reset(void)
{
    txq_reset(&g_txq);
}

void c_txq_push(uint32_t t, int is_stream)
{
    txq_push(&g_txq, t, is_stream != 0);
}

int c_txq_pop(uint32_t *t, int *is_stream)
{
    bool s = false;
    bool ok = txq_pop(&g_txq, t, &s);
    *is_stream = s ? 1 : 0;
    return ok ? 1 : 0;
}

int c_txq_unpush(void)
{
    return txq_unpush(&g_txq) ? 1 : 0;
}

uint32_t c_txq_count(void)
{
    return g_txq.count;
}

/* ---- link_watch ---- */

static link_watch_t g_watch;

void c_watch_zero(void)
{
    memset(&g_watch, 0, sizeof(g_watch));
}

void c_watch_reset(uint32_t now_ms, uint32_t accepted)
{
    link_watch_reset(&g_watch, now_ms, accepted);
}

uint32_t c_watch_poll(uint32_t now_ms, int linked, uint32_t accepted, uint32_t repair_ms, uint32_t disconnect_ms,
                      uint32_t restart_ms)
{
    return (uint32_t)link_watch_poll(&g_watch, now_ms, linked != 0, accepted, repair_ms, disconnect_ms, restart_ms);
}

/* ---- pace ---- */

/* One of the stateless functions; `op` and the meaning of a..e are listed in tests/common/mod.rs
 * (PACE_*). The 32-bit arguments arrive as int64 (a hold time is a 64-bit microsecond count). */
uint32_t c_pace_fn(uint32_t op, int64_t a, int64_t b, int64_t c, int64_t d, int64_t e)
{
    uint32_t ua = (uint32_t)a, ub = (uint32_t)b, uc = (uint32_t)c, ud = (uint32_t)d;
    switch (op) {
    case 0:
        return pace_gap_wait_us(ua, ub, uc);
    case 1:
        return pace_arrival_wait_us(ua, ub, uc, ud, e != 0);
    case 2:
        return pace_tick_due_us(ua, ub);
    case 3:
        return pace_tick_wait_us(ua, ub);
    case 4:
        return pace_tick_advance(ua, ub);
    case 5:
        return pace_hold_wait_us(a, ub);
    case 6:
        return pace_max_wait_us(ua, ub);
    case 7:
        return pace_gap_after_refusal(ua, ub);
    case 8:
        return pace_gap_after_good_streak(ua, ub);
    default:
        return pace_period_update(ua, ub);
    }
}

static pace_backoff_t g_backoff;

/* All zero: the state the Rust side starts from (`Backoff::new(0)`). */
void c_backoff_zero(void)
{
    memset(&g_backoff, 0, sizeof(g_backoff));
}

void c_backoff_reset(uint32_t floor_ms)
{
    pace_backoff_reset(&g_backoff, floor_ms);
}

int c_backoff_refusal(uint32_t call_us, uint32_t now_us, uint32_t max_ms, uint32_t window_ms)
{
    return pace_backoff_on_refusal(&g_backoff, call_us, now_us, max_ms, window_ms) ? 1 : 0;
}

int c_backoff_recover(uint32_t now_us, uint32_t floor_ms, uint32_t recover_ms)
{
    return pace_backoff_recover(&g_backoff, now_us, floor_ms, recover_ms) ? 1 : 0;
}

/* out (5): gap, has_doubling, doubled_at (0 without), has_quiet, quiet_from (0 without). The stamps
 * of a flag that is down are stale in C and have no Rust twin, so they are not compared. */
void c_backoff_state(uint32_t out[5])
{
    out[0] = g_backoff.gap_ms;
    out[1] = g_backoff.has_doubling ? 1 : 0;
    out[2] = g_backoff.has_doubling ? g_backoff.doubled_at_us : 0;
    out[3] = g_backoff.has_quiet ? 1 : 0;
    out[4] = g_backoff.has_quiet ? g_backoff.quiet_from_us : 0;
}

static pace_align_t g_align;

void c_align_zero(void)
{
    memset(&g_align, 0, sizeof(g_align));
}

uint32_t c_align_wait(uint32_t now_us, uint32_t arrival_us, uint32_t period_us, uint32_t min_age_us,
                      uint32_t max_defer_us, uint32_t settle_us)
{
    return pace_align_wait_us(&g_align, now_us, arrival_us, period_us, min_age_us, max_defer_us, settle_us);
}

void c_align_disarm(void)
{
    g_align.armed = false;
}

/* out (3): armed, frame (0 unarmed), deadline (0 unarmed). */
void c_align_state(uint32_t out[3])
{
    out[0] = g_align.armed ? 1 : 0;
    out[1] = g_align.armed ? g_align.frame_us : 0;
    out[2] = g_align.armed ? g_align.deadline_us : 0;
}

/* ---- frame_parser ---- */

#define EVENT_BUF 65536
static frame_parser_t g_parser;
static uint8_t g_events[EVENT_BUF]; /* type, len, payload ... */
static size_t g_events_len;

static void on_frame(uint8_t type, const uint8_t *payload, uint8_t len, void *user)
{
    (void)user;
    if (g_events_len + 2u + len <= EVENT_BUF) {
        g_events[g_events_len++] = type;
        g_events[g_events_len++] = len;
        memcpy(&g_events[g_events_len], payload, len);
        g_events_len += len;
    }
}

void c_parser_reset(void)
{
    frame_parser_init(&g_parser, on_frame, NULL);
    g_events_len = 0;
}

void c_parser_feed(const uint8_t *data, size_t len, uint32_t now_ms)
{
    frame_parser_feed(&g_parser, data, len, now_ms);
}

void c_parser_tick(uint32_t now_ms)
{
    frame_parser_tick(&g_parser, now_ms);
}

size_t c_parser_events(uint8_t *out, size_t cap)
{
    size_t n = g_events_len < cap ? g_events_len : cap;
    memcpy(out, g_events, n);
    return n;
}

void c_parser_stats(uint32_t out[5])
{
    out[0] = g_parser.stats.good;
    out[1] = g_parser.stats.bad_crc;
    out[2] = g_parser.stats.bad_header;
    out[3] = g_parser.stats.garbage;
    out[4] = g_parser.stats.stalled;
}

/* ---- info ---- */

/* board_id and build_tag are NUL-terminated (build_tag may be NULL). Returns the payload length, 0
 * when the C code refuses. */
size_t c_info_pack(uint8_t implementation, const uint8_t version[3], uint8_t build_flags, uint16_t capabilities,
                   uint8_t chip, uint16_t chip_revision, const uint8_t bd_addr[6], const char *board_id,
                   const char *build_tag, uint8_t *out)
{
    info_t info;
    memset(&info, 0, sizeof(info));
    info.implementation = implementation;
    memcpy(info.version, version, 3);
    info.build_flags = build_flags;
    info.capabilities = capabilities;
    info.chip = chip;
    info.chip_revision = chip_revision;
    memcpy(info.bd_addr, bd_addr, 6);
    info.board_id = board_id;
    info.build_tag = build_tag;
    return info_pack(&info, out);
}
