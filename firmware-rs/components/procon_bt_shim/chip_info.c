/*
 * Two one-liners that are not Bluedroid-internals operations but that Rust cannot express through the
 * esp-idf-sys bindings:
 *
 *  - shim_chip_revision: the chip revision for the INFO frame. esp-idf-sys's bindings.h does not include
 *    esp_chip_info.h (IDF 5.5 moved it out of esp_system.h).
 *  - shim_bt_controller_init_default: BT_CONTROLLER_INIT_CONFIG_DEFAULT() is a function-like macro that fills
 *    esp_bt_controller_config_t from this build's sdkconfig; bindgen skips such macros.
 */
#include "procon_bt_shim.h"

#include "esp_bt.h"
#include "esp_chip_info.h"

uint16_t shim_chip_revision(void)
{
    esp_chip_info_t info;
    esp_chip_info(&info);
    return info.revision; /* major * 100 + minor (v3.1 = 301) */
}

int32_t shim_bt_controller_init_default(void)
{
    esp_bt_controller_config_t cfg = BT_CONTROLLER_INIT_CONFIG_DEFAULT();
    return esp_bt_controller_init(&cfg);
}
