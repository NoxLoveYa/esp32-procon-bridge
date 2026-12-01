idf_component_register(
    SRCS
        main.c
        crc8.c
        frame_parser.c
        link.c
        info.c
        debug_log.c
        spi_image.c
        pro_report.c
        rt_config.c
        settings.c
        pace.c
        bridge_stats.c
        link_watch.c
        bt_hid.c
        bt_btc.c
    INCLUDE_DIRS "."
    PRIV_REQUIRES bt nvs_flash esp_driver_uart esp_timer esp_system esp_hw_support
)

# bt_btc.c is the only file that uses Bluedroid internals (BTC task hook, BTA link policy): give it
# the bt component's private include directories, and only it.
idf_component_get_property(bt_dir bt COMPONENT_DIR)
set(bt_stack_inc
    ${bt_dir}/common/btc/include
    ${bt_dir}/common/include
    ${bt_dir}/common/osi/include
    ${bt_dir}/porting/include
    ${bt_dir}/host/bluedroid/common/include
    ${bt_dir}/host/bluedroid/config/include
    ${bt_dir}/host/bluedroid/bta/include
    ${bt_dir}/host/bluedroid/bta/sys/include
    ${bt_dir}/host/bluedroid/bta/dm/include
    ${bt_dir}/host/bluedroid/stack/include
    ${bt_dir}/host/bluedroid/stack/btm/include
    ${bt_dir}/host/bluedroid/stack/l2cap/include
    ${bt_dir}/host/bluedroid/stack/hid/include
    ${bt_dir}/host/bluedroid/device/include
    ${bt_dir}/host/bluedroid/hci/include
)
set_source_files_properties(bt_btc.c PROPERTIES INCLUDE_DIRECTORIES "${bt_stack_inc}")
