#include "debug_log.h"

#if PROCON_DEBUG_LOG

#include <stdarg.h>
#include <stdio.h>
#include <string.h>

#include "esp_attr.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/ringbuf.h"
#include "freertos/task.h"
#include "link.h"
#include "protocol.h"

#define DBG_LINE_MAX 200      /* longer lines are truncated */
#define DBG_RING_BYTES 12288  /* between the logging tasks and the drain task */

static RingbufHandle_t s_ring;
static volatile uint32_t s_dropped;

/* esp_log_set_vprintf hook. Runs in whatever task logs (the Bluedroid BTC and BTU tasks above all):
 * format into a stack buffer, copy into the ring buffer with a zero timeout, never wait. A line
 * that does not fit is dropped and counted. Nothing from an ISR. */
static int dbg_vprintf(const char *fmt, va_list ap)
{
    if (!s_ring || xPortInIsrContext()) {
        return 0;
    }
    char line[DBG_LINE_MAX + 1];
    int n = vsnprintf(line, sizeof(line), fmt, ap);
    if (n < 0) {
        return 0;
    }
    if (n > DBG_LINE_MAX) {
        n = DBG_LINE_MAX;
    }
    while (n > 0 && (line[n - 1] == '\n' || line[n - 1] == '\r')) {
        n--;
    }
    if (n == 0) {
        return 0;
    }
    if (xRingbufferSend(s_ring, line, (size_t)n, 0) != pdTRUE) {
        s_dropped++;
    }
    return n;
}

static void drain_task(void *arg)
{
    (void)arg;
    uint32_t reported = 0;
    for (;;) {
        size_t len = 0;
        char *item = xRingbufferReceive(s_ring, &len, pdMS_TO_TICKS(500));
        if (item) {
            link_send(PROTO_TYPE_LOG, (const uint8_t *)item, (uint8_t)len);
            vRingbufferReturnItem(s_ring, item);
        }
        uint32_t d = s_dropped;
        if (d != reported) {
            link_logf("dbg: %u log lines dropped (ring full)", (unsigned)(d - reported));
            reported = d;
        }
    }
}

static const char *const s_tags[] = {"BT_BTM",  "BT_L2CAP", "BT_SDP", "BT_HIDD", "BT_HCI",
                                     "BT_APPL", "BT_BTIF",  "BT_BTC", "BT_GAP",  "BT_SMP"};

void debug_log_trace(bool on)
{
    /* The master level stays INFO (sdkconfig.debug); only the stack's own tags go to DEBUG. Off
     * means WARN: streaming at full rate floods the ring buffer with one trace per report. */
    for (size_t i = 0; i < sizeof(s_tags) / sizeof(s_tags[0]); i++) {
        esp_log_level_set(s_tags[i], on ? ESP_LOG_DEBUG : ESP_LOG_WARN);
    }
}

void debug_log_start(void)
{
    s_ring = xRingbufferCreate(DBG_RING_BYTES, RINGBUF_TYPE_NOSPLIT);
    if (!s_ring) {
        return;
    }
    xTaskCreatePinnedToCore(drain_task, "dbg_log", 3072, NULL, 2, NULL, 1);
    debug_log_trace(true);
    esp_log_set_vprintf(dbg_vprintf);
}

#endif /* PROCON_DEBUG_LOG */
