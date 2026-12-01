#include "bt_hid.h"
#include "debug_log.h"
#include "esp_system.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "info.h"
#include "link.h"
#include "nvs_flash.h"
#include "settings.h"

/* Kept as a literal: the `sed` in .github/workflows/ci.yml and release.yml and `stage --pio` (the firmware-flash
 * example) read it from this line. INFO carries the same version as numbers (INFO_FW_MAJOR/MINOR/PATCH in
 * info.h): change both together. */
#define FW_VERSION "0.3.0"

void app_main(void)
{
    esp_err_t err = nvs_flash_init();
    if (err == ESP_ERR_NVS_NO_FREE_PAGES || err == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        nvs_flash_erase();
        err = nvs_flash_init();
    }

    /* Stored settings first: the first INPUT frame may arrive as soon as the link is up. */
    if (err == ESP_OK) {
        settings_load();
    }

    /* The link comes next so every later failure can be reported to the PC. */
    esp_err_t link_err = link_init(bt_hid_on_input, bt_hid_on_input_end, bt_hid_on_command, bt_hid_on_config);
    if (link_err != ESP_OK) {
        /* No UART, nothing to report on; the Bluetooth side can still run. */
    }
    debug_log_start(); /* debug build only: the stack's trace goes out as LOG frames */
    /* A previous run may have left the PC's motors on (restart, crash): start them off. */
    link_send_neutral_rumble();
    link_send_info(); /* protocol revision 2: which firmware this is, before the boot LOG lines */
    link_logf("procon-bridge %s boot, reset reason %d", FW_VERSION, (int)esp_reset_reason());
    link_logf("settings: gap=%u mode=%u gyro=%u sniff=%u", (unsigned)settings_min_gap_ms(), (unsigned)settings_send_mode(),
              (unsigned)settings_gyro_mode(), (unsigned)settings_allow_sniff());

    if (err != ESP_OK) {
        link_logf("nvs init failed 0x%x", (unsigned)err);
    } else {
        err = bt_hid_start();
        if (err != ESP_OK) {
            link_logf("bluetooth start failed 0x%x", (unsigned)err);
        }
    }

    /* STATUS also goes out from bt_hid's own task once Bluetooth is up; this keeps it
     * flowing (as idle) if startup failed. */
    for (;;) {
        vTaskDelay(pdMS_TO_TICKS(1000));
        if (err != ESP_OK) {
            bt_hid_status_push();
        }
    }
}
