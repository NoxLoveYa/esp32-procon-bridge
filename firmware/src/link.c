#include "link.h"

#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>

#include "config.h"
#include "debug_log.h"
#include "driver/uart.h"
#include "esp_bt_device.h"
#include "esp_chip_info.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "frame_parser.h"
#include "info.h"
#include "nvs.h"
#include "protocol.h"

#define LINK_UART UART_NUM_0
#define LINK_RX_BUF 2048
#define LINK_TX_BUF 1024
#define LINK_LOG_MAX 120
#define LINK_BAD_REPORT_PERIOD_MS 5000

#define LINK_INIT_TIMEOUT_MS 2000

static link_input_cb_t s_on_input;
static link_command_cb_t s_on_command;
static link_config_cb_t s_on_config;
static link_input_end_cb_t s_on_input_end;
static bool s_input_seen; /* an INPUT frame was stored during this read (RX task only) */
static frame_parser_t s_parser;
static SemaphoreHandle_t s_tx_mutex;
static uint8_t s_tx_frame[FRAME_MAX_LEN]; /* guarded by s_tx_mutex */

/* The RX task installs the driver and reports the result here. */
static SemaphoreHandle_t s_init_done;
static esp_err_t s_init_err;

static uint32_t now_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

bool link_send(uint8_t type, const uint8_t *payload, uint8_t len)
{
    if (!s_tx_mutex) {
        return false;
    }
    xSemaphoreTake(s_tx_mutex, portMAX_DELAY);
    size_t n = frame_encode(type, payload, len, s_tx_frame);
    int written = uart_write_bytes(LINK_UART, s_tx_frame, n);
    xSemaphoreGive(s_tx_mutex);
    return written == (int)n;
}

void link_send_rumble(const uint8_t rumble[8])
{
    link_send(PROTO_TYPE_RUMBLE, rumble, PROTO_RUMBLE_LEN);
}

void link_send_neutral_rumble(void)
{
    static const uint8_t neutral[PROTO_RUMBLE_LEN] = {0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40};
    link_send_rumble(neutral);
}

void link_send_status(uint8_t state, uint8_t player_lights)
{
    const uint8_t payload[PROTO_STATUS_LEN] = {state, player_lights};
    link_send(PROTO_TYPE_STATUS, payload, PROTO_STATUS_LEN);
}

void link_send_stats(const uint8_t payload[26])
{
    link_send(PROTO_TYPE_STATS, payload, PROTO_STATS_LEN);
}

/* Our Bluetooth address for INFO. Once Bluedroid runs it is the stack's own address. Before that it is the
 * address bt_hid_start will use, the NVS blob "bdaddr" (same validity rule as bt_hid.c), or zeros on a
 * first boot, when bt_hid_start has not created it yet: a later INFO (COMMAND 0x03) then has the real one. */
static void info_bd_addr(uint8_t addr[6])
{
    const uint8_t *live = esp_bt_dev_get_address();
    if (live) {
        memcpy(addr, live, 6);
        return;
    }
    memset(addr, 0, 6);
    nvs_handle_t h;
    if (nvs_open("procon", NVS_READONLY, &h) != ESP_OK) {
        return;
    }
    uint8_t stored[6];
    size_t len = sizeof(stored);
    if (nvs_get_blob(h, "bdaddr", stored, &len) == ESP_OK && len == sizeof(stored) && (stored[0] & 0x01) == 0) {
        memcpy(addr, stored, 6);
    }
    nvs_close(h);
}

void link_send_info(void)
{
    esp_chip_info_t chip;
    esp_chip_info(&chip);

    info_t info = {
        .implementation = PROTO_INFO_IMPL_C,
        .version = {INFO_FW_MAJOR, INFO_FW_MINOR, INFO_FW_PATCH},
        .build_flags = (uint8_t)((PROCON_DEBUG_LOG ? PROTO_INFO_BUILD_DEBUG : 0) |
                                 (PROCON_BUILD_DIRTY ? PROTO_INFO_BUILD_DIRTY : 0)),
        .capabilities = (uint16_t)(PROTO_INFO_CAP_CLASSIC_HID | (PROCON_DEBUG_LOG ? PROTO_INFO_CAP_DEBUG_CMDS : 0)),
        .chip = PROTO_INFO_CHIP_ESP32, /* this firmware is built for the classic ESP32 only */
        .chip_revision = chip.revision, /* already major * 100 + minor: v3.1 = 301 */
        .board_id = PROCON_BOARD_ID,
        .build_tag = PROCON_BUILD_TAG,
    };
    info_bd_addr(info.bd_addr);

    uint8_t payload[PROTO_INFO_MAX_LEN];
    size_t n = info_pack(&info, payload);
    if (n > 0) {
        link_send(PROTO_TYPE_INFO, payload, (uint8_t)n);
    }
}

/* PONG: the PING token, then our clock. The clock is read once the TX lock is held, as late as
 * possible, so the PC's round-trip estimate does not include a wait for a LOG frame in progress. */
static void send_pong(const uint8_t token[PROTO_PING_LEN])
{
    uint8_t payload[PROTO_PONG_LEN];
    memcpy(payload, token, PROTO_PING_LEN);
    xSemaphoreTake(s_tx_mutex, portMAX_DELAY);
    uint32_t t = (uint32_t)esp_timer_get_time();
    payload[4] = (uint8_t)t;
    payload[5] = (uint8_t)(t >> 8);
    payload[6] = (uint8_t)(t >> 16);
    payload[7] = (uint8_t)(t >> 24);
    size_t n = frame_encode(PROTO_TYPE_PONG, payload, PROTO_PONG_LEN, s_tx_frame);
    uart_write_bytes(LINK_UART, s_tx_frame, n);
    xSemaphoreGive(s_tx_mutex);
}

void link_logf(const char *fmt, ...)
{
    if (!s_tx_mutex) {
        return;
    }
    char text[LINK_LOG_MAX + 1];
    va_list ap;
    va_start(ap, fmt);
#if PROCON_DEBUG_LOG
    /* Debug build: stamp the line like the stack's own log lines, so the two interleave in order. */
    int pre = snprintf(text, sizeof(text), "I (%u) app: ", (unsigned)now_ms());
    int n = vsnprintf(text + pre, sizeof(text) - (size_t)pre, fmt, ap);
    n = n < 0 ? n : n + pre;
#else
    int n = vsnprintf(text, sizeof(text), fmt, ap);
#endif
    va_end(ap);
    if (n <= 0) {
        return;
    }
    if (n > LINK_LOG_MAX) {
        n = LINK_LOG_MAX;
    }
    link_send(PROTO_TYPE_LOG, (const uint8_t *)text, (uint8_t)n);
}

static void on_frame(uint8_t type, const uint8_t *payload, uint8_t len, void *user)
{
    (void)user;
    (void)len; /* the parser already checked it against the type */
    switch (type) {
    case PROTO_TYPE_INPUT:
        /* Stored and time-stamped now; the send task is woken only after the whole read has been
         * parsed (rx_task), so a PING in the same read is answered before the higher-priority send
         * task preempts this task. */
        if (s_on_input) {
            s_on_input(payload);
            s_input_seen = true;
        }
        break;
    case PROTO_TYPE_COMMAND:
        if (s_on_command) {
            s_on_command(payload[0]);
        }
        break;
    case PROTO_TYPE_PING:
        send_pong(payload); /* the moment the frame is parsed, before any INPUT wake-up of this read */
        break;
    case PROTO_TYPE_CONFIG:
        if (s_on_config) {
            s_on_config(payload[0], (uint16_t)(payload[1] | (payload[2] << 8)));
        }
        break;
    default:
        break; /* the parser only passes the types above */
    }
}

/* Runs on the RX task, so the UART interrupt is allocated on its core (PROCON_TASK_CORE). */
static esp_err_t uart_setup(void)
{
    const uart_config_t cfg = {
        .baud_rate = PROCON_UART_BAUD,
        .data_bits = UART_DATA_8_BITS,
        .parity = UART_PARITY_DISABLE,
        .stop_bits = UART_STOP_BITS_1,
        .flow_ctrl = UART_HW_FLOWCTRL_DISABLE,
        .source_clk = UART_SCLK_DEFAULT,
    };
    esp_err_t err = uart_driver_install(LINK_UART, LINK_RX_BUF, LINK_TX_BUF, 0, NULL, 0);
    if (err != ESP_OK) {
        return err;
    }
    err = uart_param_config(LINK_UART, &cfg);
    if (err != ESP_OK) {
        return err;
    }
    /* With the console off nothing routes UART0 to the USB-serial chip's pins: do it here. */
    err = uart_set_pin(LINK_UART, PROCON_UART_TX_PIN, PROCON_UART_RX_PIN, UART_PIN_NO_CHANGE,
                       UART_PIN_NO_CHANGE);
    if (err != ESP_OK) {
        return err;
    }
    /* Hand bytes to the RX task as soon as they arrive: a low FIFO threshold and a short idle
     * timeout, instead of the driver defaults (120 bytes / 10 symbols). */
    err = uart_set_rx_full_threshold(LINK_UART, PROCON_UART_RX_FULL_THRESH);
    if (err != ESP_OK) {
        return err;
    }
    err = uart_set_rx_timeout(LINK_UART, PROCON_UART_RX_TIMEOUT_SYMBOLS);
    if (err != ESP_OK) {
        return err;
    }
    return uart_flush_input(LINK_UART);
}

static void rx_task(void *arg)
{
    (void)arg;
    uint8_t buf[128];
    uint32_t last_report_ms = now_ms();
    frame_stats_t reported = {0};

    s_init_err = uart_setup();
    xSemaphoreGive(s_init_done);
    if (s_init_err != ESP_OK) {
        vTaskDelete(NULL);
    }

    for (;;) {
        /* uart_read_bytes waits for the full length, so block for one byte only, then take what
         * is already buffered without waiting: no added latency on a short INPUT frame. */
        int n = uart_read_bytes(LINK_UART, buf, 1, pdMS_TO_TICKS(10));
        if (n > 0) {
            size_t avail = 0;
            if (uart_get_buffered_data_len(LINK_UART, &avail) == ESP_OK && avail > 0) {
                if (avail > sizeof(buf) - 1) {
                    avail = sizeof(buf) - 1;
                }
                int more = uart_read_bytes(LINK_UART, buf + 1, (uint32_t)avail, 0);
                if (more > 0) {
                    n += more;
                }
            }
        }
        uint32_t t = now_ms();
        if (n > 0) {
            s_input_seen = false;
            frame_parser_feed(&s_parser, buf, (size_t)n, t);
            if (s_input_seen && s_on_input_end) {
                s_on_input_end(); /* wake the send task: every PING of this read is answered */
            }
        }
        frame_parser_tick(&s_parser, t);

        /* Bad frames are dropped silently; a short summary goes to the PC at most every 5 s. */
        if ((uint32_t)(t - last_report_ms) >= LINK_BAD_REPORT_PERIOD_MS) {
            last_report_ms = t;
            const frame_stats_t *s = &s_parser.stats;
            uint32_t crc = s->bad_crc - reported.bad_crc;
            uint32_t hdr = s->bad_header - reported.bad_header;
            uint32_t stall = s->stalled - reported.stalled;
            if (crc || hdr || stall) {
                link_logf("link: dropped %u bad-crc %u bad-header %u stalled in 5s",
                          (unsigned)crc, (unsigned)hdr, (unsigned)stall);
            }
            reported = *s;
        }
    }
}

esp_err_t link_init(link_input_cb_t on_input, link_input_end_cb_t on_input_end, link_command_cb_t on_command,
                    link_config_cb_t on_config)
{
    s_on_input = on_input;
    s_on_input_end = on_input_end;
    s_on_command = on_command;
    s_on_config = on_config;
    frame_parser_init(&s_parser, on_frame, NULL);

    s_tx_mutex = xSemaphoreCreateMutex();
    s_init_done = xSemaphoreCreateBinary();
    if (!s_tx_mutex || !s_init_done) {
        return ESP_ERR_NO_MEM;
    }

    if (xTaskCreatePinnedToCore(rx_task, "link_rx", 4096, NULL, PROCON_RX_TASK_PRIO, NULL, PROCON_TASK_CORE) !=
        pdPASS) {
        return ESP_ERR_NO_MEM;
    }
    if (xSemaphoreTake(s_init_done, pdMS_TO_TICKS(LINK_INIT_TIMEOUT_MS)) != pdTRUE) {
        return ESP_ERR_TIMEOUT;
    }
    return s_init_err;
}
