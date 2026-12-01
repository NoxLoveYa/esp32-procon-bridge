idf_component_register(
    SRCS
        bt_shim.c
        chip_info.c
        debug_hook.c
    INCLUDE_DIRS "include"
    PRIV_REQUIRES bt esp_hw_support esp_ringbuf freertos log
)

# bt_shim.c is the only file that uses Bluedroid internals (BTC task hook, BTA link policy, HCI, the
# private control blocks): give it the bt component's private include directories, and only it. The
# list is the one of the C firmware's src/CMakeLists.txt (`git show d7ca66d:firmware/src/CMakeLists.txt`).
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
set_source_files_properties(bt_shim.c PROPERTIES INCLUDE_DIRECTORIES "${bt_stack_inc}")

# Design risk K3: the shim reads private struct layouts, so it must compile clean against exactly this IDF.
# esp-idf-sys puts -w (no warnings at all) in CMAKE_C_FLAGS, which would make -Werror an empty promise: drop
# it here. The change is local to this component's directory.
string(REGEX REPLACE "(^| )-w( |$)" " " CMAKE_C_FLAGS "${CMAKE_C_FLAGS}")
set_source_files_properties(bt_shim.c chip_info.c debug_hook.c PROPERTIES COMPILE_OPTIONS "-Wall;-Wno-unused-function;-Werror")
