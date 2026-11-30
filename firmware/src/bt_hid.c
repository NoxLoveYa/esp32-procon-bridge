/*
 * Bluedroid Classic Bluetooth HID device emulating a Nintendo Switch Pro Controller.
 *
 * Tasks / contexts (cores and priorities: config.h):
 *   - Bluedroid BTC task (core 0): hidd_cb / gap_cb / sdp_cb. Answers subcommands synchronously.
 *                  The link policy calls (bt_btc.h) run here only.
 *   - send_task:   streams 0x30 input reports. Woken by the link RX task after the INPUT frames of
 *                  a read and by an esp_timer for the end of the min gap, so it never polls.
 *   - mgr_task:    everything slow or blocking (NVS, connect attempts, forgetting the host).
 *   - link RX task: calls bt_hid_on_input / bt_hid_on_input_end / bt_hid_on_command / bt_hid_on_config.
 *
 * "Send" in this file and in STATS means the stack accepted the report into its queue
 * (esp_bt_hid_device_send_report returned, ESP_HIDD_SEND_REPORT_EVT came back): not air time.
 */
#include "bt_hid.h"

#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

#include "bridge_stats.h"
#include "bt_btc.h"
#include "config.h"
#include "esp_bt.h"
#include "esp_bt_device.h"
#include "esp_bt_main.h"
#include "esp_gap_bt_api.h"
#include "esp_hidd_api.h"
#include "esp_mac.h"
#include "esp_random.h"
#include "esp_sdp_api.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "link.h"
#include "nvs.h"
#include "pace.h"
#include "pro_report.h"
#include "protocol.h"
#include "settings.h"

#define NVS_NS "procon"
#define NVS_KEY_ADDR "bdaddr"
#define NVS_KEY_HOST "host"

#define SUBCOMMAND_LOG_LIMIT 40 /* subcommands logged per connection */
#define CONNECT_STUCK_MS 12000
#define BUSY_FAILS_BEFORE_RESTART 5
#define FORGET_TIMEOUT_MS 3000
/* A button press wakes the idle firmware into reconnecting; with no link after this long it idles again. */
#define WAKE_GIVEUP_MS 30000

/* The Pro Controller's Bluetooth HID report descriptor (SDP attribute 0x0206), 170 bytes.
 * Report IDs 0x21/0x30/0x31/0x32/0x33/0x3F input, 0x01/0x10/0x11/0x12 output. Same bytes as
 * the SDP record of nxbt (MIT) and HOJA-ESP32-Baseband, except output 0x10 which is 9 bytes long
 * (packet number + 8 rumble bytes) in HOJA and on a real controller. */
static const uint8_t k_hid_desc[] = {
    0x05, 0x01, 0x09, 0x05, 0xa1, 0x01, 0x06, 0x01, 0xff, 0x85, 0x21, 0x09,
    0x21, 0x75, 0x08, 0x95, 0x30, 0x81, 0x02, 0x85, 0x30, 0x09, 0x30, 0x75,
    0x08, 0x95, 0x30, 0x81, 0x02, 0x85, 0x31, 0x09, 0x31, 0x75, 0x08, 0x96,
    0x69, 0x01, 0x81, 0x02, 0x85, 0x32, 0x09, 0x32, 0x75, 0x08, 0x96, 0x69,
    0x01, 0x81, 0x02, 0x85, 0x33, 0x09, 0x33, 0x75, 0x08, 0x96, 0x69, 0x01,
    0x81, 0x02, 0x85, 0x3f, 0x05, 0x09, 0x19, 0x01, 0x29, 0x10, 0x15, 0x00,
    0x25, 0x01, 0x75, 0x01, 0x95, 0x10, 0x81, 0x02, 0x05, 0x01, 0x09, 0x39,
    0x15, 0x00, 0x25, 0x07, 0x75, 0x04, 0x95, 0x01, 0x81, 0x42, 0x05, 0x09,
    0x75, 0x04, 0x95, 0x01, 0x81, 0x01, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31,
    0x09, 0x33, 0x09, 0x34, 0x16, 0x00, 0x00, 0x27, 0xff, 0xff, 0x00, 0x00,
    0x75, 0x10, 0x95, 0x04, 0x81, 0x02, 0x06, 0x01, 0xff, 0x85, 0x01, 0x09,
    0x01, 0x75, 0x08, 0x95, 0x30, 0x91, 0x02, 0x85, 0x10, 0x09, 0x10, 0x75,
    0x08, 0x95, 0x09, 0x91, 0x02, 0x85, 0x11, 0x09, 0x11, 0x75, 0x08, 0x95,
    0x30, 0x91, 0x02, 0x85, 0x12, 0x09, 0x12, 0x75, 0x08, 0x95, 0x30, 0x91,
    0x02, 0xc0,
};
_Static_assert(sizeof(k_hid_desc) == 170, "Pro Controller HID descriptor is 170 bytes");

/* Bluedroid copies 50 bytes from each of these, whatever the string length. */
static char s_app_name[50] = "Wireless Gamepad";
static char s_app_desc[50] = "Gamepad";
static char s_app_provider[50] = "Nintendo";

/* ---- state ---- */

static pro_t s_pro;
static SemaphoreHandle_t s_pro_mutex; /* guards s_pro and serialises report sends */

static portMUX_TYPE s_in_lock = portMUX_INITIALIZER_UNLOCKED;
static pro_input_t s_input;
static int64_t s_input_us;     /* esp_timer time the last byte of the newest INPUT frame was parsed */
static bool s_input_valid;
static bool s_input_unsent;    /* the newest INPUT frame is not carried by a report yet */
static uint32_t s_input_period_us; /* EWMA of the INPUT interval, 0 = not known (arrival alignment) */

/* Counters of the STATS frame and the send-call timestamps awaiting their send-complete event. */
static portMUX_TYPE s_stats_lock = portMUX_INITIALIZER_UNLOCKED;
static bridge_stats_t s_stats;
static txq_t s_txq;

static uint8_t s_bd_addr[6];
static uint8_t s_host[6];
static volatile bool s_have_host;

static volatile uint8_t s_state = PROTO_STATE_IDLE;
static volatile bool s_connected;
static volatile bool s_streaming;
static volatile uint32_t s_hold_until_ms; /* no reports before this time */
/* Set once a sleep / disconnect / forget is requested or the link closes, until the next connection:
 * no 0x30 report is sent any more, so a send can never make the stack page the host by itself. */
static volatile bool s_closing;
/* Congestion back-off of the gap (pace.h). s_backoff and the two send stamps below are guarded by
 * s_pace_lock; s_gap_ms mirrors s_backoff.gap_ms for lock-free reads: the effective min gap in ms,
 * the configured one doubled by back-off after refused sends. */
static portMUX_TYPE s_pace_lock = portMUX_INITIALIZER_UNLOCKED;
static pace_backoff_t s_backoff;
static volatile uint32_t s_gap_ms;
static volatile uint32_t s_sub_logged;

/* Power mode of the link, from ESP_BT_GAP_MODE_CHG_EVT. */
static volatile uint16_t s_sniff_interval;  /* 0.625 ms slots, 0 = active mode */
static volatile uint32_t s_sniff_entries;   /* sniff entries on this connection */
static volatile uint32_t s_sniff_entries_logged;
static volatile bool s_sniff_forced;        /* sniff entered although the policy was cleared on this link */
static volatile bool s_pause_done;          /* the one sniff pause of this connection was used */
static volatile bool s_pause_active;        /* reports held back after entering sniff */
static volatile uint32_t s_pause_start_ms;
/* The live link's BD address, and whether BTA's per-peer link policy has sniff/park/hold cleared on
 * it (settings_allow_sniff() == 0). Both are touched in the BTC task only (hidd_cb, bt_btc_run). */
static uint8_t s_link_addr[6];
static bool s_peer_sniff_cleared;

/* connect bookkeeping (mgr_task, with flags set from callbacks) */
static volatile bool s_connect_inflight;
static uint32_t s_connect_start_ms;
static volatile uint32_t s_next_connect_ms;
static volatile uint32_t s_connect_fails;
static volatile uint32_t s_busy_fails;
static volatile uint8_t s_auth_fails;

/* requests handed to mgr_task */
static volatile bool s_save_host_req;
static volatile bool s_forget_req;
static volatile bool s_disconnect_req;
static volatile bool s_host_gone_req;
static volatile bool s_vc_unplug_done;
static volatile bool s_vc_unplug_failed;
/* The Switch sent subcommand 0x06 arg 0 (set HCI state: disconnect): it goes to sleep. The
 * next disconnect then leaves us idle instead of reconnecting; a button press wakes us. */
static volatile bool s_sleep_requested;
static volatile bool s_asleep;   /* idle after such a disconnect */
static volatile bool s_wake_req; /* button seen while asleep, handled by mgr_task */
static volatile bool s_forgetting;
static uint32_t s_forget_deadline_ms;
/* After a button press woke the idle firmware: give up and go idle again at this time. */
static volatile bool s_wake_giveup_active;
static uint32_t s_wake_giveup_ms;
/* esp_timer time (us, low 32 bits) of the last 0x30 report handed to the stack (0 = none since the
 * connect) and of the one before it, which stands again when the stack refuses the newest. The
 * min gap and the gyro scaling use the time since the last report that really went out. */
static volatile uint32_t s_last_sent_us;
static volatile uint32_t s_prev_sent_us;

static volatile uint32_t s_log_cod_at_ms; /* 0 = nothing to log */

static TaskHandle_t s_mgr_task;
static TaskHandle_t s_send_task;
static esp_timer_handle_t s_send_timer;
static bool s_tasks_started;

/* Notification bits of the send task. */
#define NOTIFY_INPUT (1u << 0) /* a new INPUT frame arrived */
#define NOTIFY_TIMER (1u << 1) /* the gap / hold wait ended */
#define NOTIFY_WAKE (1u << 2)  /* connection, config or state changed: look again */

static uint32_t now_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

static bool time_reached(uint32_t t, uint32_t deadline)
{
    return (int32_t)(t - deadline) >= 0;
}

static void notify_mgr(void)
{
    if (s_mgr_task) {
        xTaskNotifyGive(s_mgr_task);
    }
}

/* ---- status ---- */

void bt_hid_status_push(void)
{
    link_send_status(s_state, s_pro.player_lights);
}

static void set_state(uint8_t state)
{
    if (s_state != state) {
        s_state = state;
        bt_hid_status_push();
    }
}

/* ---- NVS ---- */

static esp_err_t nvs_get6(const char *key, uint8_t out[6])
{
    nvs_handle_t h;
    esp_err_t err = nvs_open(NVS_NS, NVS_READONLY, &h);
    if (err != ESP_OK) {
        return err;
    }
    size_t len = 6;
    err = nvs_get_blob(h, key, out, &len);
    nvs_close(h);
    if (err == ESP_OK && len != 6) {
        err = ESP_ERR_INVALID_SIZE;
    }
    return err;
}

static esp_err_t nvs_set6(const char *key, const uint8_t in[6])
{
    nvs_handle_t h;
    esp_err_t err = nvs_open(NVS_NS, NVS_READWRITE, &h);
    if (err != ESP_OK) {
        return err;
    }
    err = nvs_set_blob(h, key, in, 6);
    if (err == ESP_OK) {
        err = nvs_commit(h);
    }
    nvs_close(h);
    return err;
}

static esp_err_t nvs_erase_key_safe(const char *key)
{
    nvs_handle_t h;
    esp_err_t err = nvs_open(NVS_NS, NVS_READWRITE, &h);
    if (err != ESP_OK) {
        return err;
    }
    err = nvs_erase_key(h, key);
    if (err == ESP_ERR_NVS_NOT_FOUND) {
        err = ESP_OK;
    }
    if (err == ESP_OK) {
        err = nvs_commit(h);
    }
    nvs_close(h);
    return err;
}

/* Our own BD address: Nintendo OUI + 3 random bytes, generated once and kept in NVS. */
static esp_err_t load_or_create_bd_addr(uint8_t addr[6])
{
    if (nvs_get6(NVS_KEY_ADDR, addr) == ESP_OK && (addr[0] & 0x01) == 0) {
        return ESP_OK;
    }
    const uint8_t oui[3] = {PROCON_OUI};
    memcpy(addr, oui, 3);
    esp_fill_random(&addr[3], 3);
    return nvs_set6(NVS_KEY_ADDR, addr);
}

/* ---- rumble on drop ---- */

/* Tell the PC to stop its motors, and forget the cached rumble so the next real rumble from
 * the Switch is sent even when it equals the last one before the drop. */
static void send_neutral_rumble(void)
{
    link_send_neutral_rumble();
    if (s_pro_mutex) {
        xSemaphoreTake(s_pro_mutex, portMAX_DELAY);
        s_pro.rumble_valid = false;
        xSemaphoreGive(s_pro_mutex);
    }
}

/* ---- input from the PC ---- */

void bt_hid_on_input(const uint8_t payload[45])
{
    int64_t t = esp_timer_get_time(); /* the frame's last byte was just parsed */
    portENTER_CRITICAL(&s_in_lock);
    if (s_input_valid) {
        s_input_period_us = pace_period_update(s_input_period_us, (uint32_t)(t - s_input_us));
    }
    memcpy(&s_input, payload, sizeof(s_input));
    s_input_us = t;
    s_input_valid = true;
    s_input_unsent = true; /* a frame still waiting for a report is superseded: no wait sample */
    portEXIT_CRITICAL(&s_in_lock);

    portENTER_CRITICAL(&s_stats_lock);
    stats_on_input(&s_stats);
    portEXIT_CRITICAL(&s_stats_lock);

    /* A real Pro Controller wakes on a button press: any button (not the charging-grip bit 0x80
     * or the unused 0x40 of the shared byte) leaves the idle state we entered on a Switch sleep. */
    if (s_asleep && (payload[0] | (payload[1] & 0x3F) | payload[2]) != 0) {
        s_wake_req = true;
        notify_mgr();
    }
}

/* Called by the link RX task once the frames of a read are handled (a PING of that read has been
 * answered): the send task has a higher priority and runs at once on this core. */
void bt_hid_on_input_end(void)
{
    if (s_send_task) {
        xTaskNotify(s_send_task, NOTIFY_INPUT, eSetBits);
    }
}

/* Which INPUT frame a snapshot carries, for the wait statistic. */
typedef struct {
    int64_t arrival_us;
    bool unsent; /* first report to carry this frame */
} input_ref_t;

/* The newest INPUT frame is not carried by a report yet: its arrival time (low 32 bits, us) and the
 * current INPUT period estimate. */
static bool input_pending_info(uint32_t *arrival_us, uint32_t *period_us)
{
    bool pending;
    portENTER_CRITICAL(&s_in_lock);
    pending = s_input_valid && s_input_unsent;
    *arrival_us = (uint32_t)s_input_us;
    *period_us = s_input_period_us;
    portEXIT_CRITICAL(&s_in_lock);
    return pending;
}

/* Copy the latest input, or neutral when none arrived for PROTO_INPUT_TIMEOUT_MS. With ref, the
 * frame counts as carried by a report from now on (see input_unsent_restore). */
static bool input_snapshot(pro_input_t *out, input_ref_t *ref)
{
    bool fresh;
    portENTER_CRITICAL(&s_in_lock);
    fresh = s_input_valid && (esp_timer_get_time() - s_input_us) < (int64_t)PROTO_INPUT_TIMEOUT_MS * 1000;
    if (fresh) {
        memcpy(out, &s_input, sizeof(*out));
        if (ref) {
            ref->arrival_us = s_input_us;
            ref->unsent = s_input_unsent;
            s_input_unsent = false;
        }
    }
    portEXIT_CRITICAL(&s_in_lock);
    if (!fresh) {
        pro_input_neutral(out);
        if (ref) {
            ref->unsent = false;
        }
    }
    return fresh;
}

/* The report did not go out: the frame is still waiting for its first one. */
static void input_unsent_restore(const input_ref_t *ref)
{
    portENTER_CRITICAL(&s_in_lock);
    if (ref->unsent && s_input_us == ref->arrival_us) {
        s_input_unsent = true;
    }
    portEXIT_CRITICAL(&s_in_lock);
}

static uint8_t timer_byte(void)
{
    return (uint8_t)(esp_timer_get_time() / 5000); /* about 5 ms per tick */
}

/* ---- report sending ---- */

/* The stamp s_last_sent_us / s_prev_sent_us hold for a call at t_us (0 means "none", so never 0). */
static uint32_t sent_stamp(uint32_t t_us)
{
    return t_us ? t_us : 1;
}

/* Send an input report. Every call is queued with its time (and whether it is a 0x30 report) so
 * the send-complete event, which comes back in the same order, can be timed. t_call_us is the time
 * of the call, taken by the caller (the send task stamps s_last_sent_us with it before the call, so
 * a refusal event that arrives on core 0 before the call returns finds the stamp in place). */
static esp_err_t send_input_report(uint8_t id, const uint8_t body[PRO_REPORT_LEN], int64_t t_call_us)
{
    uint8_t tmp[PRO_REPORT_LEN];
    memcpy(tmp, body, sizeof(tmp)); /* the API wants non-const; it deep-copies */
    bool is_stream = id == 0x30;
    portENTER_CRITICAL(&s_stats_lock);
    txq_push(&s_txq, (uint32_t)t_call_us, is_stream);
    portEXIT_CRITICAL(&s_stats_lock);
    esp_err_t err = esp_bt_hid_device_send_report(ESP_HIDD_REPORT_TYPE_INTRDATA, id, PRO_REPORT_LEN, tmp);
    if (err != ESP_OK) {
        portENTER_CRITICAL(&s_stats_lock); /* refused at the call: no event will follow */
        txq_unpush(&s_txq);
        if (is_stream) {
            stats_on_refused(&s_stats);
        }
        portEXIT_CRITICAL(&s_stats_lock);
    }
    return err;
}

/* What on_send_complete learned about the event. */
typedef struct {
    bool is_stream;     /* a 0x30 report: from the event's report id */
    bool call_known;    /* call_us is the time of the call this event answers (approximate pairing) */
    uint32_t call_us;
} send_done_t;

/* Send-complete event of the stack. Whether it is a 0x30 report comes from the event itself (its
 * report id), never from the queue: a refused 0x21 reply must not look like a refused stream
 * report. The call it answers is the oldest one still queued (events keep call order); that pairing
 * is approximate, so a queued entry of the other kind is discarded without a timing sample. */
static send_done_t on_send_complete(uint8_t report_id, bool ok)
{
    send_done_t d = {.is_stream = report_id == 0x30, .call_known = false, .call_us = 0};
    bool q_stream = false;
    uint32_t t0 = 0;
    uint32_t now = (uint32_t)esp_timer_get_time();
    portENTER_CRITICAL(&s_stats_lock);
    bool queued = txq_pop(&s_txq, &t0, &q_stream);
    d.call_known = queued && q_stream == d.is_stream;
    d.call_us = t0;
    if (d.is_stream) {
        if (ok) {
            stats_on_accepted(&s_stats);
        } else {
            stats_on_refused(&s_stats);
        }
        if (d.call_known) {
            stats_on_done(&s_stats, now - t0);
        }
    }
    portEXIT_CRITICAL(&s_stats_lock);
    return d;
}

static void send_timer_cb(void *arg)
{
    (void)arg;
    xTaskNotify(s_send_task, NOTIFY_TIMER, eSetBits);
}

/* Which cadence the send task follows; the fixed-tick anchor restarts when it changes. */
enum { PHASE_NONE, PHASE_HANDSHAKE, PHASE_FIXED, PHASE_ON_ARRIVAL };

/* Quiet time since the last refusal halves a backed-off gap (pace.h); every send-task pass checks. */
static void backoff_recover(uint32_t now_us)
{
    bool halved;
    uint32_t gap;
    portENTER_CRITICAL(&s_pace_lock);
    halved = pace_backoff_recover(&s_backoff, now_us, settings_min_gap_ms(), PROCON_GAP_RECOVER_MS);
    s_gap_ms = s_backoff.gap_ms;
    gap = s_backoff.gap_ms;
    portEXIT_CRITICAL(&s_pace_lock);
    if (halved) {
        link_logf("no refusal for %d ms, gap back to %u ms", PROCON_GAP_RECOVER_MS, (unsigned)gap);
    }
}

/* No back-off: the effective gap is the configured one (a connection, or a CONFIG of the gap). */
static void backoff_reset(void)
{
    portENTER_CRITICAL(&s_pace_lock);
    pace_backoff_reset(&s_backoff, settings_min_gap_ms());
    s_gap_ms = s_backoff.gap_ms;
    portEXIT_CRITICAL(&s_pace_lock);
}

static void send_task(void *arg)
{
    (void)arg;
    uint32_t tick_us = 0;      /* previous tick of the fixed cadence (handshake, send mode 0) */
    int phase = PHASE_NONE;
    bool was_fresh = false;
    pace_align_t align = {0};  /* arrival alignment: the deferral running for the pending frame */

    for (;;) {
        uint32_t bits;
        if (!s_connected || s_closing) {
            phase = PHASE_NONE;
            align.armed = false;
            xTaskNotifyWait(0, UINT32_MAX, &bits, portMAX_DELAY); /* on_connected wakes us */
            continue;
        }

        int64_t now64 = esp_timer_get_time();
        uint32_t now_us = (uint32_t)now64;
        backoff_recover(now_us);
        bool streaming = s_streaming;
        uint32_t gap_ms = streaming ? s_gap_ms : PROCON_HANDSHAKE_INTERVAL_MS;
        int want = !streaming ? PHASE_HANDSHAKE : (settings_send_mode() == 1 ? PHASE_ON_ARRIVAL : PHASE_FIXED);
        if (want != phase) {
            phase = want;
            tick_us = now_us;
        }

        /* How long until a report may go out: the min gap since the last accepted send, or the
         * keep-alive deadline when no new frame is waiting (mode 1); the next fixed tick (mode 0,
         * handshake); and never during a hold (back-off, sniff pause). */
        uint32_t due_us = 0;
        uint32_t wait_us;
        if (phase == PHASE_ON_ARRIVAL) {
            uint32_t arrival_us, period_us;
            bool pending = input_pending_info(&arrival_us, &period_us);
            wait_us = pace_arrival_wait_us(now_us, s_last_sent_us, gap_ms, PROCON_KEEPALIVE_MS, pending);
            wait_us = pace_max_wait_us(wait_us, pace_hold_wait_us(now64, s_hold_until_ms));
            if (wait_us == 0 && pending && PROCON_ALIGN_TO_ARRIVAL) {
                /* The gap is over and a frame waits: if it is already old (the report's phase has
                 * crept away from the INPUT grid), the next INPUT is due soon; send that one
                 * instead (deadline: max defer, then the old frame goes). */
                wait_us = pace_align_wait_us(&align, now_us, arrival_us, period_us, PROCON_ALIGN_MIN_AGE_US,
                                             PROCON_ALIGN_MAX_DEFER_US, PROCON_ALIGN_SETTLE_US);
            }
        } else {
            due_us = pace_tick_due_us(tick_us, gap_ms);
            wait_us = pace_tick_wait_us(due_us, now_us);
            wait_us = pace_max_wait_us(wait_us, pace_hold_wait_us(now64, s_hold_until_ms));
        }
        if (wait_us > 0) {
            /* Sleep until the deadline (microsecond timer) or until an event changes it: a new
             * INPUT frame (mode 1: it may be sent the moment the gap allows), a config change,
             * a connection. A timer that fires late or twice only makes the loop look again. The
             * wait is bounded as well, so a lost wake-up costs one pass, not the stream. */
            uint32_t bound_ms = (wait_us / 1000u > gap_ms ? wait_us / 1000u : gap_ms) + 20u;
            esp_timer_stop(s_send_timer); /* fails when it is not running: fine */
            esp_timer_start_once(s_send_timer, wait_us);
            xTaskNotifyWait(0, UINT32_MAX, &bits, pdMS_TO_TICKS(bound_ms));
            continue;
        }
        align.armed = false;
        esp_timer_stop(s_send_timer);

        /* Time to send: the newest INPUT, or a keep-alive from the last state when none is new. */
        if (phase != PHASE_ON_ARRIVAL) {
            tick_us = pace_tick_advance(due_us, now_us);
        }
        if (s_pause_active) {
            s_pause_active = false;
            link_logf("sniff pause over: reports held %u ms (configured %d ms)",
                      (unsigned)(now_ms() - s_pause_start_ms), PROCON_SNIFF_PAUSE_MS);
        }

        pro_input_t in;
        input_ref_t ref;
        bool fresh = input_snapshot(&in, &ref);
        if (fresh != was_fresh) {
            was_fresh = fresh;
            link_logf(fresh ? "input: active" : "input: none for %d ms, neutral", PROTO_INPUT_TIMEOUT_MS);
        }

        uint8_t body[PRO_REPORT_LEN];
        bool ready;
        /* The Switch integrates 15 ms per report: the gyro covers the real time since the last
         * report that went out (see the gyro scaling mode). */
        uint32_t elapsed = pro_elapsed_us(now_us, s_last_sent_us, gap_ms * 1000u);
        xSemaphoreTake(s_pro_mutex, portMAX_DELAY);
        pro_build_full(&s_pro, &in, timer_byte(), elapsed, (uint8_t)settings_gyro_mode(), body);
        ready = pro_streaming_ready(&s_pro, now_ms());
        xSemaphoreGive(s_pro_mutex);
        /* Not under the mutex: the send can block on a full Bluedroid queue whose consumer
         * (the BTC task, in hidd_cb) may be waiting for that mutex. */
        if (s_connected && !s_closing) {
            int64_t t_call = esp_timer_get_time();
            uint32_t stamp = sent_stamp((uint32_t)t_call);
            /* Stamp first, undo on failure: a refusal event from core 0 may arrive before the call
             * returns, and it rolls the stamp back only if it still equals its own call time. */
            portENTER_CRITICAL(&s_pace_lock);
            s_prev_sent_us = s_last_sent_us;
            s_last_sent_us = stamp;
            portEXIT_CRITICAL(&s_pace_lock);
            if (send_input_report(0x30, body, t_call) == ESP_OK) {
                if (ref.unsent) {
                    portENTER_CRITICAL(&s_stats_lock);
                    stats_on_wait(&s_stats, (uint32_t)(t_call - ref.arrival_us));
                    portEXIT_CRITICAL(&s_stats_lock);
                }
            } else {
                /* The call failed (the stack is not ready, busy, no memory): nothing was sent. Hold
                 * off like after a refusal, or the loop would retry at once, for ever. */
                portENTER_CRITICAL(&s_pace_lock);
                if (s_last_sent_us == stamp) {
                    s_last_sent_us = s_prev_sent_us;
                }
                portEXIT_CRITICAL(&s_pace_lock);
                s_hold_until_ms = now_ms() + PROCON_SEND_BACKOFF_MS;
                input_unsent_restore(&ref);
            }
        } else {
            input_unsent_restore(&ref); /* closing: nothing is sent */
        }

        if (ready && !s_streaming && s_connected && !s_closing) {
            s_streaming = true;
            set_state(PROTO_STATE_STREAMING);
            link_logf("handshake done, streaming 0x30: min gap %u ms, mode %u", (unsigned)s_gap_ms,
                      (unsigned)settings_send_mode());
        }
    }
}

/* Result of a send call (send-complete event, BTC task). Recovery of a backed-off gap is by time and
 * runs in the send task (backoff_recover), so a good send needs no bookkeeping. */
static void note_send_result(bool ok, const send_done_t *d)
{
    if (!d->is_stream) {
        if (!ok) {
            s_hold_until_ms = now_ms() + PROCON_SEND_BACKOFF_MS; /* a refused reply backs off too */
        }
        return; /* the gap bookkeeping follows the 0x30 stream only */
    }
    if (ok) {
        return;
    }
    /* The stack refused the report (congestion): hold, and slow down if the congestion goes on
     * (at most one doubling per window, see pace_backoff_on_refusal). */
    s_hold_until_ms = now_ms() + PROCON_SEND_BACKOFF_MS;
    uint32_t now = (uint32_t)esp_timer_get_time();
    uint32_t call = d->call_known ? d->call_us : now; /* unknown call: count it as recent */
    bool doubled;
    uint32_t gap;
    portENTER_CRITICAL(&s_pace_lock);
    /* The refused one carried nothing: its motion goes into the next report. Roll the "last sent"
     * time back only if it is still this call's (a newer send may have replaced it since). */
    if (d->call_known) {
        uint32_t stamp = sent_stamp(d->call_us);
        if (s_last_sent_us == stamp) {
            s_last_sent_us = s_prev_sent_us;
        } else if (s_prev_sent_us == stamp) {
            s_prev_sent_us = 0; /* the one before the newest was refused too: its predecessor is unknown */
        }
    }
    doubled = pace_backoff_on_refusal(&s_backoff, call, now, PROCON_GAP_MAX_MS, PROCON_GAP_BACKOFF_WINDOW_MS);
    s_gap_ms = s_backoff.gap_ms;
    gap = s_backoff.gap_ms;
    portEXIT_CRITICAL(&s_pace_lock);
    if (doubled) {
        link_logf("send refused, gap now %u ms", (unsigned)gap);
    }
}

/* ---- sniff policy ---- */

/* Link policy that every new ACL link starts with (btm_acl.c / btm_sec.c write it right after link
 * set-up). Without the sniff bit the local controller refuses sniff requests, both Bluedroid's own
 * (its HID power-management table asks for sniff, 10..18 slots, right after each report) and the
 * Switch's. Takes effect on the next connection; the running link is not touched (see
 * apply_peer_sniff_policy). BTC task only. */
static void apply_default_link_policy(void)
{
    uint16_t policy = settings_allow_sniff() ? PROCON_LINK_POLICY_DEFAULT : PROCON_LINK_POLICY_NO_SNIFF;
    bt_btc_set_default_policy(policy);
    link_logf("link policy 0x%04X: sniff %s from the next connection", (unsigned)policy,
              settings_allow_sniff() ? "allowed" : "refused");
}

/* The default policy above never reaches BTA: Bluedroid's HID power manager decides from BTA's own
 * per-peer link_policy (bta_dm_pm_set_mode), copied from BTA's default when the ACL came up. So the
 * live link is changed through bta_sys_clear_policy / bta_sys_set_policy (bt_btc.c), which update
 * that record, write the policy to the controller, and wake a link that is in sniff. BTC task only. */
static void apply_peer_sniff_policy(void)
{
    if (!s_connected) {
        return;
    }
    bool want_cleared = settings_allow_sniff() == 0;
    if (want_cleared == s_peer_sniff_cleared) {
        return;
    }
    bt_btc_set_peer_sniff(!want_cleared, s_link_addr);
    s_peer_sniff_cleared = want_cleared;
    link_logf("sniff %s on this link (key 0x04 = %u)", want_cleared ? "cleared in the link policy" : "allowed again",
              (unsigned)settings_allow_sniff());
}

/* Key 0x04 changed (CONFIG, RX task): hop to the BTC task and apply it to the default policy and
 * to the live link there. bt_btc_run posts a BTC_PID_ALARM message, so it runs next to hidd_cb. */
static void policy_changed_cb(void *arg)
{
    (void)arg;
    apply_default_link_policy();
    apply_peer_sniff_policy();
}

/* ---- mode changes ---- */

static void enter_pairing(void)
{
    s_connect_inflight = false;
    set_state(PROTO_STATE_DISCOVER);
    /* LIMITED discoverable on purpose: Bluedroid then keeps the CoD service bit 0x2000 set
     * (CoD 0x002508), which the Switch 2 needs to page us; GENERAL would clear it. In this
     * mode Bluedroid answers both the limited and the general inquiry access code. */
    esp_bt_gap_set_scan_mode(ESP_BT_CONNECTABLE, ESP_BT_LIMITED_DISCOVERABLE);
    s_log_cod_at_ms = now_ms() + 500;
    link_logf("pairing: discoverable as '%s' (open Change Grip/Order on the Switch)", PROCON_DEVICE_NAME);
}

static uint32_t retry_delay_ms(uint32_t fails)
{
    return fails < 2 ? 1500 : (fails < 5 ? 3000 : 5000);
}

static void enter_connecting(uint32_t delay_ms)
{
    s_connect_inflight = false;
    s_next_connect_ms = now_ms() + delay_ms;
    set_state(PROTO_STATE_CONNECTING);
    /* Connectable so the console can also page us; not discoverable. */
    esp_bt_gap_set_scan_mode(ESP_BT_CONNECTABLE, ESP_BT_NON_DISCOVERABLE);
    notify_mgr();
}

static void on_connected(const uint8_t *addr)
{
    xSemaphoreTake(s_pro_mutex, portMAX_DELAY);
    pro_session_reset(&s_pro);
    xSemaphoreGive(s_pro_mutex);

    s_connect_inflight = false;
    s_connect_fails = 0;
    s_busy_fails = 0;
    s_auth_fails = 0;
    s_sleep_requested = false;
    s_asleep = false;
    s_wake_req = false;
    s_sub_logged = 0;
    s_streaming = false;
    s_closing = false;
    portENTER_CRITICAL(&s_pace_lock);
    pace_backoff_reset(&s_backoff, settings_min_gap_ms());
    s_gap_ms = s_backoff.gap_ms;
    s_last_sent_us = 0;
    s_prev_sent_us = 0;
    portEXIT_CRITICAL(&s_pace_lock);
    portENTER_CRITICAL(&s_in_lock);
    s_input_period_us = 0; /* learned again from this session's INPUT frames */
    portEXIT_CRITICAL(&s_in_lock);
    s_sniff_interval = 0;
    s_sniff_entries = 0;
    s_sniff_entries_logged = 0;
    s_sniff_forced = false;
    s_pause_done = false;
    s_pause_active = false;
    memcpy(s_link_addr, addr, 6);
    s_peer_sniff_cleared = false; /* a new ACL link starts with BTA's full default policy */
    portENTER_CRITICAL(&s_stats_lock);
    txq_reset(&s_txq);
    stats_reset(&s_stats);
    portEXIT_CRITICAL(&s_stats_lock);
    s_wake_giveup_active = false;
    s_hold_until_ms = now_ms() + PROCON_FIRST_REPORT_DELAY_MS;

    if (!s_have_host || memcmp(s_host, addr, 6) != 0) {
        memcpy((void *)s_host, addr, 6);
        s_have_host = true;
        s_save_host_req = true;
        notify_mgr();
    }
    s_connected = true;
    if (s_send_task) {
        xTaskNotify(s_send_task, NOTIFY_WAKE, eSetBits);
    }

    /* Stay out of the radio's way while streaming: no page/inquiry scan. */
    esp_bt_gap_set_scan_mode(ESP_BT_NON_CONNECTABLE, ESP_BT_NON_DISCOVERABLE);
    set_state(PROTO_STATE_HANDSHAKE);
    link_logf("connected to %02X:%02X:%02X:%02X:%02X:%02X", addr[0], addr[1], addr[2], addr[3], addr[4], addr[5]);
}

/* The link is gone, or a connect attempt failed. Bluedroid reports a failed attempt as an OPEN
 * and/or a CLOSE event, so the same failure can arrive twice: only the first one counts. */
static void on_disconnected(void)
{
    bool was_connected = s_connected;
    bool was_inflight = s_connect_inflight;
    s_connected = false;
    s_streaming = false;
    s_connect_inflight = false;
    s_sniff_interval = 0;
    if (was_connected) {
        send_neutral_rumble();
    }
    if (s_forgetting) {
        return; /* the forget flow decides what happens next */
    }
    if (!was_connected && !was_inflight) {
        return; /* duplicate event, or a failed incoming attempt: nothing to change */
    }
    if (!was_connected && s_asleep) {
        return; /* a wake-up attempt that failed after we gave up and went idle again */
    }
    if (!was_connected) {
        s_connect_fails++;
    }
    if (was_connected && s_sleep_requested && s_have_host) {
        /* The Switch asked us to disconnect (it sleeps): stay idle, as a real Pro Controller.
         * Connectable but neither discoverable nor paging; a button press resumes reconnecting. */
        s_sleep_requested = false;
        s_asleep = true;
        s_wake_req = false;
        s_connect_fails = 0;
        set_state(PROTO_STATE_IDLE);
        esp_bt_gap_set_scan_mode(ESP_BT_CONNECTABLE, ESP_BT_NON_DISCOVERABLE);
        link_logf("disconnected, Switch asleep: idle until a button is pressed");
        return;
    }
    if (s_have_host) {
        enter_connecting(was_connected ? 1000 : retry_delay_ms(s_connect_fails));
    } else {
        enter_pairing();
    }
    if (was_connected) {
        link_logf("disconnected");
    }
}

/* ---- Switch output reports ---- */

static void handle_output(uint8_t report_id, const uint8_t *data, size_t len)
{
    pro_input_t in;
    input_snapshot(&in, NULL);

    pro_result_t res;
    xSemaphoreTake(s_pro_mutex, portMAX_DELAY);
    pro_handle_output(&s_pro, report_id, data, len, &in, timer_byte(), now_ms(), &res);
    xSemaphoreGive(s_pro_mutex);

    if (res.has_reply && s_connected) {
        send_input_report(res.reply_id, res.reply, esp_timer_get_time());
    }
    if (res.rumble_changed) {
        link_send_rumble(res.rumble);
    }
    if (res.lights_changed) {
        bt_hid_status_push();
    }
    if (res.request_disconnect) {
        s_closing = true; /* from now on no 0x30 goes out: a send must not page the Switch again */
        s_sleep_requested = true; /* the drop that follows leaves us idle, not reconnecting */
        s_disconnect_req = true;
        notify_mgr();
    }
    if (res.subcommand >= 0 && s_sub_logged < SUBCOMMAND_LOG_LIMIT) {
        s_sub_logged++;
        if (res.subcommand == 0x10 && len >= 15) {
            link_logf("sub 0x10 spi read %02X%02X%02X%02X len %u", data[13], data[12], data[11], data[10],
                      (unsigned)data[14]);
        } else {
            link_logf("sub 0x%02X", res.subcommand);
        }
    }
}

/* ---- HID device callbacks ---- */

static void sdp_cb(esp_sdp_cb_event_t event, esp_sdp_cb_param_t *param)
{
    switch (event) {
    case ESP_SDP_INIT_EVT:
        if (param->init.status == ESP_SDP_SUCCESS) {
            esp_bluetooth_sdp_record_t rec;
            memset(&rec, 0, sizeof(rec));
            rec.dip.hdr.type = ESP_SDP_TYPE_DIP_SERVER;
            rec.dip.hdr.rfcomm_channel_number = -1;
            rec.dip.hdr.l2cap_psm = -1;
            rec.dip.hdr.profile_version = 0x0103;
            rec.dip.vendor = PROCON_USB_VID;
            rec.dip.vendor_id_source = ESP_SDP_VENDOR_ID_SRC_USB;
            rec.dip.product = PROCON_USB_PID;
            rec.dip.version = 0x0001;
            rec.dip.primary_record = true;
            esp_sdp_create_record(&rec);
        } else {
            link_logf("sdp init failed %d (no Device ID record)", (int)param->init.status);
        }
        break;
    case ESP_SDP_CREATE_RECORD_COMP_EVT:
        if (param->create_record.status != ESP_SDP_SUCCESS) {
            link_logf("sdp DI record failed %d", (int)param->create_record.status);
        }
        break;
    default:
        break;
    }
}

static void start_tasks(void);

static void hidd_cb(esp_hidd_cb_event_t event, esp_hidd_cb_param_t *param)
{
    switch (event) {
    case ESP_HIDD_INIT_EVT:
        if (param->init.status == ESP_HIDD_SUCCESS) {
            static esp_hidd_app_param_t app;
            static esp_hidd_qos_param_t qos; /* all zero, as BlueCubeMod */
            app.name = s_app_name;
            app.description = s_app_desc;
            app.provider = s_app_provider;
            app.subclass = ESP_HID_CLASS_GPD; /* 0x08: gamepad */
            app.desc_list = (uint8_t *)k_hid_desc;
            app.desc_list_len = sizeof(k_hid_desc);
            esp_bt_hid_device_register_app(&app, &qos, &qos);
        } else {
            link_logf("hid init failed %d", (int)param->init.status);
        }
        break;

    case ESP_HIDD_REGISTER_APP_EVT:
        if (param->register_app.status != ESP_HIDD_SUCCESS) {
            link_logf("hid register app failed %d", (int)param->register_app.status);
            break;
        }
        {
            esp_bt_cod_t cod = {
                .service = PROCON_COD_SERVICE,
                .major = PROCON_COD_MAJOR,
                .minor = PROCON_COD_MINOR,
            };
            /* Set before scan is enabled: the controller latches the CoD when scanning starts. */
            esp_bt_gap_set_cod(cod, ESP_BT_INIT_COD);
            esp_sdp_register_callback(sdp_cb);
            esp_sdp_init();
        }
        apply_default_link_policy(); /* the DM is up (it set its own default policy on enable): override it */
        if (!s_tasks_started) {
            start_tasks();
        }
        if (s_have_host) {
            link_logf("reconnect to stored host %02X:%02X:%02X:%02X:%02X:%02X", s_host[0], s_host[1], s_host[2],
                      s_host[3], s_host[4], s_host[5]);
            enter_connecting(300);
        } else {
            enter_pairing();
        }
        break;

    case ESP_HIDD_OPEN_EVT:
        if (param->open.status != ESP_HIDD_BUSY) {
            s_busy_fails = 0; /* the restart needs BUSY failures in a row: any other result breaks the run */
        }
        if (param->open.status == ESP_HIDD_SUCCESS && param->open.conn_status == ESP_HIDD_CONN_STATE_CONNECTED) {
            on_connected(param->open.bd_addr);
            /* The link and BTA's record of it exist now: clear sniff there when it is refused
             * (settings_allow_sniff() == 0). Here, in the BTC task, never from core 1. */
            apply_peer_sniff_policy();
        } else if (param->open.status == ESP_HIDD_SUCCESS && param->open.conn_status == ESP_HIDD_CONN_STATE_CONNECTING) {
            /* attempt in progress */
        } else {
            if (param->open.status == ESP_HIDD_BUSY) {
                s_busy_fails++;
            }
            if (s_connect_fails < 3 || (s_connect_fails % 10) == 0) {
                link_logf("connect failed (status %d)", (int)param->open.status);
            }
            if (!s_connected) {
                on_disconnected();
            }
        }
        break;

    case ESP_HIDD_CLOSE_EVT:
        s_closing = true; /* the link is going or gone: stop the stream before anything else */
        if (param->close.conn_status == ESP_HIDD_CONN_STATE_DISCONNECTED) {
            on_disconnected();
        }
        break;

    case ESP_HIDD_SEND_REPORT_EVT: {
        /* Every send call has exactly one event, in call order. A send refused early in the BTC task
         * (BUSY, not initialised) reports report_type 0 instead of INPUT, so the timing queue is
         * advanced for every event; only INPUT events drive the back-off, as before. */
        bool ok = param->send_report.status == ESP_HIDD_SUCCESS;
        send_done_t done = on_send_complete(param->send_report.report_id, ok);
        if (param->send_report.report_type == ESP_HIDD_REPORT_TYPE_INPUT && s_connected) {
            note_send_result(ok, &done);
        }
        break;
    }

    case ESP_HIDD_INTR_DATA_EVT:
        handle_output(param->intr_data.report_id, param->intr_data.data, param->intr_data.len);
        break;

    case ESP_HIDD_SET_REPORT_EVT:
        if (param->set_report.report_type == ESP_HIDD_REPORT_TYPE_OUTPUT) {
            handle_output(param->set_report.report_id, param->set_report.data, param->set_report.len);
        }
        esp_bt_hid_device_report_error(ESP_HID_PAR_HANDSHAKE_RSP_SUCCESS);
        break;

    case ESP_HIDD_GET_REPORT_EVT:
        if (param->get_report.report_type == ESP_HIDD_REPORT_TYPE_INPUT && param->get_report.report_id == 0x30) {
            pro_input_t in;
            input_snapshot(&in, NULL);
            uint8_t body[PRO_REPORT_LEN];
            uint32_t nominal_ms = s_streaming ? s_gap_ms : PROCON_HANDSHAKE_INTERVAL_MS;
            xSemaphoreTake(s_pro_mutex, portMAX_DELAY);
            pro_build_full(&s_pro, &in, timer_byte(), nominal_ms * 1000u, (uint8_t)settings_gyro_mode(), body);
            xSemaphoreGive(s_pro_mutex);
            if (!s_closing) {
                send_input_report(0x30, body, esp_timer_get_time()); /* queued like every send: its event is in order */
            }
        } else {
            esp_bt_hid_device_report_error(ESP_HID_PAR_HANDSHAKE_RSP_ERR_INVALID_REP_ID);
        }
        break;

    case ESP_HIDD_VC_UNPLUG_EVT:
        s_closing = true;
        if (s_forgetting) {
            if (param->vc_unplug.status == ESP_HIDD_SUCCESS) {
                s_vc_unplug_done = true;
            } else {
                s_vc_unplug_failed = true;
            }
        } else {
            /* The Switch removed us (virtual cable unplug): forget it and wait to be paired again. */
            s_connected = false;
            s_streaming = false;
            s_host_gone_req = true;
        }
        notify_mgr();
        break;

    default:
        break;
    }
}

/* ---- GAP callback ---- */

static void gap_cb(esp_bt_gap_cb_event_t event, esp_bt_gap_cb_param_t *param)
{
    switch (event) {
    case ESP_BT_GAP_AUTH_CMPL_EVT:
        if (param->auth_cmpl.stat == ESP_BT_STATUS_SUCCESS) {
            link_logf("auth ok");
            s_auth_fails = 0;
        } else {
            link_logf("auth failed, status %d", (int)param->auth_cmpl.stat);
            /* Three failed authentications against the stored Switch in a row: it forgot us. */
            if (s_have_host && !s_connected && memcmp(param->auth_cmpl.bda, s_host, 6) == 0 &&
                ++s_auth_fails >= 3) {
                link_logf("stored Switch keeps refusing our key, forgetting it");
                s_forget_req = true;
                notify_mgr();
            }
        }
        break;

    case ESP_BT_GAP_CFM_REQ_EVT: /* Just Works / numeric comparison: accept */
        esp_bt_gap_ssp_confirm_reply(param->cfm_req.bda, true);
        break;

    case ESP_BT_GAP_PIN_REQ_EVT: { /* legacy pairing fallback */
        esp_bt_pin_code_t pin = {'0', '0', '0', '0'};
        esp_bt_gap_pin_reply(param->pin_req.bda, true, 4, pin);
        break;
    }

    case ESP_BT_GAP_MODE_CHG_EVT: {
        bool sniff = param->mode_chg.mode == ESP_BT_PM_MD_SNIFF;
        /* Reported in STATS: the sniff interval in 0.625 ms slots, 0 in every other mode. */
        s_sniff_interval = sniff ? param->mode_chg.interval : 0;
        if (sniff) {
            /* Counted, and logged once a second when the count changed (status_task): sniff can
             * come and go many times a second, so there is no line per change. "Forced" only when
             * sniff was entered although the policy was cleared on this link. */
            s_sniff_entries++;
            if (!settings_allow_sniff() && s_peer_sniff_cleared) {
                s_sniff_forced = true;
            }
            /* pokeldn: reports sent right after the link enters sniff mode get lost/congest. Hold
             * for the first entry of a connection only, and only before streaming started; later
             * entries (BTA asks again after every report) would stall the stream over and over. */
            if (!s_pause_done && !s_streaming) {
                s_pause_done = true;
                s_pause_start_ms = now_ms();
                s_pause_active = true;
                s_hold_until_ms = s_pause_start_ms + PROCON_SNIFF_PAUSE_MS;
            }
        }
        break;
    }

    case ESP_BT_GAP_ACL_DISCONN_CMPL_STAT_EVT:
        link_logf("acl disconnected, reason 0x%02X", (unsigned)param->acl_disconn_cmpl_stat.reason);
        break;

    default:
        break;
    }
}

/* ---- manager task: slow operations ---- */

static void remove_all_bonds(void)
{
    int n = esp_bt_gap_get_bond_device_num();
    if (n <= 0) {
        return;
    }
    esp_bd_addr_t *list = malloc(sizeof(esp_bd_addr_t) * (size_t)n);
    if (!list) {
        return;
    }
    int count = n;
    if (esp_bt_gap_get_bond_device_list(&count, list) == ESP_OK) {
        for (int i = 0; i < count; i++) {
            esp_bt_gap_remove_bond_device(list[i]);
        }
    }
    free(list);
}

static void finish_forget(bool clean)
{
    send_neutral_rumble(); /* also before a restart: the PC must not keep rumbling */
    remove_all_bonds();
    s_forget_req = false; /* resends of the command that arrived during the forget must not start another */
    if (!clean) {
        /* Bluedroid may still hold the old host as its virtual cable: a reboot clears that state. */
        link_logf("forget: unplug failed, restarting");
        vTaskDelay(pdMS_TO_TICKS(100));
        esp_restart();
    }
    s_forgetting = false;
    s_vc_unplug_done = false;
    s_vc_unplug_failed = false;
    s_connected = false;
    s_streaming = false;
    s_auth_fails = 0;
    s_connect_fails = 0;
    s_sleep_requested = false;
    s_asleep = false; /* forget always ends in pairing mode, whatever the idle state was */
    s_wake_req = false;
    s_wake_giveup_active = false;
    enter_pairing();
}

static void start_forget(uint32_t t)
{
    s_forget_req = false;
    s_forgetting = true;
    s_vc_unplug_done = false;
    s_vc_unplug_failed = false;
    s_forget_deadline_ms = t + FORGET_TIMEOUT_MS;
    s_closing = true; /* no 0x30 while the virtual-cable unplug goes out */
    s_have_host = false;
    nvs_erase_key_safe(NVS_KEY_HOST);
    link_logf("forget: host cleared");
    send_neutral_rumble();
    if (esp_bt_hid_device_virtual_cable_unplug() != ESP_OK) {
        finish_forget(false);
    }
}

static void do_connect(uint32_t t)
{
    s_connect_inflight = true;
    s_connect_start_ms = t;
    uint8_t host[6];
    memcpy(host, (const void *)s_host, 6);
    esp_err_t err = esp_bt_hid_device_connect(host);
    if (err != ESP_OK) {
        s_connect_inflight = false;
        s_connect_fails++;
        s_next_connect_ms = t + retry_delay_ms(s_connect_fails);
    }
}

static void mgr_task(void *arg)
{
    (void)arg;
    for (;;) {
        ulTaskNotifyTake(pdTRUE, pdMS_TO_TICKS(200));
        uint32_t t = now_ms();

        settings_persist(); /* flash write: only here, never on the UART or send task */

        if (s_log_cod_at_ms && time_reached(t, s_log_cod_at_ms)) {
            s_log_cod_at_ms = 0;
            esp_bt_cod_t cod;
            if (esp_bt_gap_get_cod(&cod) == ESP_OK) {
                uint32_t value = ((uint32_t)cod.service << 13) | ((uint32_t)cod.major << 8) |
                                 ((uint32_t)cod.minor << 2) | cod.reserved_2;
                link_logf("class of device 0x%06X (want 0x002508)", (unsigned)value);
            }
        }

        if (s_save_host_req) {
            s_save_host_req = false;
            uint8_t host[6];
            memcpy(host, (const void *)s_host, 6);
            nvs_set6(NVS_KEY_HOST, host);
        }

        if (s_host_gone_req) {
            s_host_gone_req = false;
            s_have_host = false;
            nvs_erase_key_safe(NVS_KEY_HOST);
            s_connected = false;
            s_streaming = false;
            s_sleep_requested = false;
            s_asleep = false;
            s_wake_req = false;
            s_wake_giveup_active = false;
            send_neutral_rumble();
            link_logf("Switch unplugged us; waiting for pairing");
            enter_pairing();
            continue;
        }

        if (s_wake_req) {
            s_wake_req = false;
            if (s_asleep && s_have_host && !s_connected && !s_forgetting) {
                s_asleep = false;
                s_connect_fails = 0;
                link_logf("button pressed while idle: reconnecting");
                s_wake_giveup_active = true;
                s_wake_giveup_ms = t + WAKE_GIVEUP_MS;
                enter_connecting(0);
            }
        }
        if (s_wake_giveup_active) {
            if (s_connected || s_state != PROTO_STATE_CONNECTING || !s_have_host) {
                s_wake_giveup_active = false; /* connected, or something else took over */
            } else if (time_reached(t, s_wake_giveup_ms) && !s_forgetting) {
                /* The Switch is not answering the wake-up: idle again until the next button press. */
                s_wake_giveup_active = false;
                s_asleep = true;
                s_wake_req = false;
                s_connect_inflight = false;
                s_connect_fails = 0;
                set_state(PROTO_STATE_IDLE);
                esp_bt_gap_set_scan_mode(ESP_BT_CONNECTABLE, ESP_BT_NON_DISCOVERABLE);
                link_logf("no reconnect after %d s: idle until a button is pressed", WAKE_GIVEUP_MS / 1000);
            }
        }

        if (s_forget_req && !s_forgetting) {
            start_forget(t);
        }
        if (s_forgetting) {
            if (s_vc_unplug_done) {
                finish_forget(true);
            } else if (s_vc_unplug_failed || time_reached(t, s_forget_deadline_ms)) {
                finish_forget(false);
            }
            continue;
        }

        if (s_disconnect_req) {
            s_disconnect_req = false;
            if (s_connected) {
                link_logf("Switch asked to disconnect");
                s_closing = true; /* stop every 0x30 before the stack is asked to disconnect */
                if (esp_bt_hid_device_disconnect() != ESP_OK) {
                    s_sleep_requested = false; /* no drop will follow: a later one is not a sleep */
                    s_closing = false;         /* still connected: resume the stream */
                    if (s_send_task) {
                        xTaskNotify(s_send_task, NOTIFY_WAKE, eSetBits);
                    }
                }
            }
        }

        if (s_connect_inflight && (uint32_t)(t - s_connect_start_ms) > CONNECT_STUCK_MS) {
            s_connect_inflight = false;
            s_connect_fails++;
            s_next_connect_ms = t + retry_delay_ms(s_connect_fails);
        }
        if (s_busy_fails >= BUSY_FAILS_BEFORE_RESTART) {
            /* The HID layer is stuck "connecting"; only a restart clears it. */
            link_logf("hid layer stuck busy, restarting");
            vTaskDelay(pdMS_TO_TICKS(100));
            esp_restart();
        }

        if (s_state == PROTO_STATE_CONNECTING && s_have_host && !s_connected && !s_connect_inflight &&
            time_reached(t, s_next_connect_ms)) {
            do_connect(t);
        }
    }
}

/* STATS frame (PROTOCOL.md 0x23): the last second, then the counters start over. */
static void push_stats(void)
{
    bridge_stats_t snap;
    portENTER_CRITICAL(&s_stats_lock);
    snap = s_stats;
    stats_reset(&s_stats);
    portEXIT_CRITICAL(&s_stats_lock);

    const stats_context_t ctx = {
        .sniff_interval = s_sniff_interval,
        .min_gap_ms = (uint16_t)settings_min_gap_ms(),
        .send_mode = (uint16_t)settings_send_mode(),
        .gyro_mode = (uint16_t)settings_gyro_mode(),
        .allow_sniff = (uint16_t)settings_allow_sniff(),
        .effective_gap_ms = (uint16_t)s_gap_ms,
    };
    uint8_t payload[STATS_PAYLOAD_LEN];
    stats_pack(&snap, &ctx, payload);
    link_send_stats(payload);
}

static void status_task(void *arg)
{
    (void)arg;
    for (;;) {
        vTaskDelay(pdMS_TO_TICKS(1000));
        bt_hid_status_push();
        if (s_state == PROTO_STATE_HANDSHAKE || s_state == PROTO_STATE_STREAMING) {
            push_stats();
        }
        /* Link power mode: one line per second, and only when the number of sniff entries changed. */
        uint32_t entries = s_sniff_entries;
        if (entries != s_sniff_entries_logged) {
            uint32_t added = entries - s_sniff_entries_logged;
            uint16_t interval = s_sniff_interval;
            unsigned ms100 = (unsigned)interval * 125 / 2; /* 0.625 ms per slot, in 1/100 ms */
            s_sniff_entries_logged = entries;
            if (interval) {
                link_logf("link mode: %u sniff entries (+%u), now sniff %u slots (%u.%02u ms)%s", (unsigned)entries,
                          (unsigned)added, (unsigned)interval, ms100 / 100, ms100 % 100,
                          s_sniff_forced ? ", entered although sniff is cleared on this link: the Switch forced it" : "");
            } else {
                link_logf("link mode: %u sniff entries (+%u), now active%s", (unsigned)entries, (unsigned)added,
                          s_sniff_forced ? ", sniff entered although cleared on this link: the Switch forced it" : "");
            }
        }
    }
}

static void start_tasks(void)
{
    s_tasks_started = true;
    const esp_timer_create_args_t targs = {.callback = send_timer_cb, .name = "send_gap"};
    esp_timer_create(&targs, &s_send_timer);
    xTaskCreatePinnedToCore(mgr_task, "bt_mgr", 4096, NULL, 4, &s_mgr_task, PROCON_TASK_CORE);
    xTaskCreatePinnedToCore(send_task, "bt_send", 4096, NULL, PROCON_SEND_TASK_PRIO, &s_send_task, PROCON_TASK_CORE);
    xTaskCreatePinnedToCore(status_task, "bt_status", 2048, NULL, 3, NULL, PROCON_TASK_CORE);
}

/* ---- commands from the PC ---- */

void bt_hid_on_command(uint8_t command)
{
    switch (command) {
    case PROTO_CMD_FORGET:
        if (s_forgetting) {
            break; /* a forget is already running (the PC resends until the host is gone) */
        }
        link_logf("command: forget host");
        s_forget_req = true;
        notify_mgr();
        break;
    case PROTO_CMD_REQUEST_STATUS:
        bt_hid_status_push();
        break;
    default:
        link_logf("command: unknown 0x%02X", (unsigned)command);
        break;
    }
}

/* CONFIG frame (PROTOCOL.md 0x13). Runs on the UART RX task: no blocking work here. */
void bt_hid_on_config(uint8_t key, uint16_t value)
{
    rtcfg_result_t r = settings_apply(key, value);
    if (r == RTCFG_REJECTED) {
        link_logf("cfg 0x%02X rejected", (unsigned)key);
        return;
    }
    if (r == RTCFG_RESET) {
        link_logf("cfg 0xFF reset: gap=%u mode=%u gyro=%u sniff=%u", (unsigned)settings_min_gap_ms(),
                  (unsigned)settings_send_mode(), (unsigned)settings_gyro_mode(), (unsigned)settings_allow_sniff());
    } else {
        link_logf("cfg 0x%02X=%u", (unsigned)key, (unsigned)value);
    }

    if (key == PROTO_CFG_MIN_GAP || key == PROTO_CFG_RESET) {
        backoff_reset(); /* also ends a back-off that had raised the gap */
    }
    if (key == PROTO_CFG_ALLOW_SNIFF || key == PROTO_CFG_RESET) {
        /* The BTC task writes the default link policy and changes the live link (not this core-1
         * task). If the message cannot be queued the change still applies at the next OPEN. */
        if (!bt_btc_run(policy_changed_cb, NULL)) {
            link_logf("sniff policy change not queued: applies at the next connection");
        }
    }
    notify_mgr(); /* mgr_task writes NVS */
    if (s_send_task) {
        xTaskNotify(s_send_task, NOTIFY_WAKE, eSetBits); /* mode / gap changed: look again */
    }
}

/* ---- startup ---- */

esp_err_t bt_hid_start(void)
{
    s_pro_mutex = xSemaphoreCreateMutex();
    if (!s_pro_mutex) {
        return ESP_ERR_NO_MEM;
    }
    backoff_reset();

    /* BD address: set the base MAC before the controller starts. BT MAC = base MAC + 2 in the last byte. */
    uint8_t want[6];
    esp_err_t err = load_or_create_bd_addr(want);
    if (err != ESP_OK) {
        return err;
    }
    uint8_t base[6];
    memcpy(base, want, 6);
    base[5] = (uint8_t)(want[5] - 2);
    err = esp_base_mac_addr_set(base);
    if (err != ESP_OK) {
        return err;
    }

    s_have_host = nvs_get6(NVS_KEY_HOST, (uint8_t *)s_host) == ESP_OK;

    /* Classic Bluetooth only: give the BLE memory back before the controller starts. */
    err = esp_bt_controller_mem_release(ESP_BT_MODE_BLE);
    if (err != ESP_OK) {
        return err;
    }
    esp_bt_controller_config_t bt_cfg = BT_CONTROLLER_INIT_CONFIG_DEFAULT();
    if ((err = esp_bt_controller_init(&bt_cfg)) != ESP_OK) {
        return err;
    }
    if ((err = esp_bt_controller_enable(ESP_BT_MODE_CLASSIC_BT)) != ESP_OK) {
        return err;
    }
    /* No modem sleep (also off in sdkconfig.defaults: CONFIG_BTDM_CTRL_MODEM_SLEEP=n, and no PM). */
    esp_err_t sleep_err = esp_bt_sleep_disable();
    /* Max BR/EDR TX power, before any RF activity (default max is +3 dBm). */
    esp_err_t power_err = esp_bredr_tx_power_set(PROCON_BT_TX_POWER_MIN, PROCON_BT_TX_POWER_MAX);
    if ((err = esp_bluedroid_init()) != ESP_OK) {
        return err;
    }
    if ((err = esp_bluedroid_enable()) != ESP_OK) {
        return err;
    }

    const uint8_t *actual = esp_bt_dev_get_address();
    memcpy(s_bd_addr, actual, 6);
    pro_init(&s_pro, s_bd_addr);
    esp_power_level_t pmin = ESP_PWR_LVL_N12, pmax = ESP_PWR_LVL_N12;
    esp_bredr_tx_power_get(&pmin, &pmax);
    link_logf("bt: sleep_disable 0x%x, tx power set 0x%x (levels %d..%d, +9 dBm is %d)", (unsigned)sleep_err,
              (unsigned)power_err, (int)pmin, (int)pmax, (int)ESP_PWR_LVL_P9);
    link_logf("bd addr %02X:%02X:%02X:%02X:%02X:%02X%s", s_bd_addr[0], s_bd_addr[1], s_bd_addr[2], s_bd_addr[3],
              s_bd_addr[4], s_bd_addr[5], memcmp(want, actual, 6) == 0 ? "" : " (differs from wanted)");

    if ((err = esp_bt_gap_register_callback(gap_cb)) != ESP_OK) {
        return err;
    }
    esp_bt_gap_set_device_name(PROCON_DEVICE_NAME);

    /* Secure Simple Pairing, no input/output: "Just Works", which is what the Switch does. */
    esp_bt_io_cap_t iocap = ESP_BT_IO_CAP_NONE;
    esp_bt_gap_set_security_param(ESP_BT_SP_IOCAP_MODE, &iocap, sizeof(iocap));

    if ((err = esp_bt_hid_device_register_callback(hidd_cb)) != ESP_OK) {
        return err;
    }
    return esp_bt_hid_device_init(); /* continues in hidd_cb: INIT -> REGISTER_APP -> pair/reconnect */
}
