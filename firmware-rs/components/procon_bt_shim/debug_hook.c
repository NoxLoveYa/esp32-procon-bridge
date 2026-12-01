/*
 * Debug build only (CONFIG_PROCON_DEBUG_LOG, set by sdkconfig.debug): routes the ESP-IDF log output, which
 * carries the Bluedroid trace of every layer, into a FreeRTOS ring buffer. The Rust side drains the ring into
 * LOG frames (PROTOCOL.md 0x22), so the PC bridge prints it. Ported from the C firmware's debug_log.c:
 * only the vprintf hook is C, because stable Rust cannot take a va_list (docs/V2-DESIGN.md D4).
 *
 * A build without CONFIG_PROCON_DEBUG_LOG compiles the functions to stubs.
 */
#include "sdkconfig.h" /* before the test below: nothing else includes it first, and without it every build is a stub */
#include "procon_bt_shim.h"

#if CONFIG_PROCON_DEBUG_LOG

#include <stdarg.h>
#include <stdio.h>

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/ringbuf.h"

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
    char line[SHIM_DEBUG_LINE_MAX + 1];
    int n = vsnprintf(line, sizeof(line), fmt, ap);
    if (n < 0) {
        return 0;
    }
    if (n > SHIM_DEBUG_LINE_MAX) {
        n = SHIM_DEBUG_LINE_MAX;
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

bool shim_debug_log_start(size_t bytes)
{
    if (s_ring) {
        return true;
    }
    s_ring = xRingbufferCreate(bytes, RINGBUF_TYPE_NOSPLIT);
    if (!s_ring) {
        return false;
    }
    esp_log_set_vprintf(dbg_vprintf);
    return true;
}

const char *shim_debug_log_receive(size_t *len, uint32_t timeout_ms)
{
    if (!s_ring) {
        return NULL;
    }
    return (const char *)xRingbufferReceive(s_ring, len, pdMS_TO_TICKS(timeout_ms));
}

void shim_debug_log_return(const char *item)
{
    if (s_ring && item) {
        vRingbufferReturnItem(s_ring, (void *)item);
    }
}

uint32_t shim_debug_log_dropped(void)
{
    return s_dropped;
}

#else /* !CONFIG_PROCON_DEBUG_LOG */

bool shim_debug_log_start(size_t bytes)
{
    (void)bytes;
    return false;
}

const char *shim_debug_log_receive(size_t *len, uint32_t timeout_ms)
{
    (void)len;
    (void)timeout_ms;
    return NULL;
}

void shim_debug_log_return(const char *item)
{
    (void)item;
}

uint32_t shim_debug_log_dropped(void)
{
    return 0;
}

#endif
