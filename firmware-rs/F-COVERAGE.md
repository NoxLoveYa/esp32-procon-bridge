# F-id coverage: where each behaviour of the parity list lives

Review table of work package 13 (docs/V2-DESIGN.md section 2, F01-F82): every id and the `file:line` of the
function that does it, in this crate (`firmware-rs`), in `procon-fw-core` or in `procon-protocol`. The core's
rows also name the simulation tests: `app/crates/procon-fw-core/src/bridge/README.md`. Line numbers are those of
the work package 13 tree and drift; the function names in the last column are the stable part.

| ID | file:line | What |
|---|---|---|
| F01 | firmware-rs/src/platform/espidf/nvs_store.rs:34 | nvs_store::init, EspDefaultNvsPartition::take |
| F02 | firmware-rs/src/main.rs:55 | Bridge::load_settings before link::start |
| F03 | firmware-rs/src/main.rs:60 | link::start before bt start |
| F04 | firmware-rs/src/main.rs:67 | Bridge::boot (neutral RUMBLE) |
| F05 | app/crates/procon-fw-core/src/bridge/mod.rs:306 | Bridge::boot (boot + settings LOG) |
| F06 | firmware-rs/src/main.rs:78 | main: failed start, STATUS idle each second |
| F07 | firmware-rs/sdkconfig.defaults:31 | sdkconfig.defaults (check_sdkconfig.py) |
| F08 | firmware-rs/build.rs:181 | build.rs PROCON_* overrides |
| F09 | firmware-rs/src/platform/espidf/uart_link.rs:43 | Uart::install (threshold, timeout, flush) |
| F10 | firmware-rs/src/link.rs:177 | driver installed inside rx_task |
| F11 | firmware-rs/src/link.rs:189 | rx_loop |
| F12 | app/crates/procon-protocol/src/esp_parser.rs:62 | procon_protocol::EspParser |
| F13 | firmware-rs/src/link.rs:247 | rx_loop: link: dropped |
| F14 | firmware-rs/src/link.rs:86 | link::send (one mutex, one buffer) |
| F15 | firmware-rs/src/link.rs:99 | link::send_pong |
| F16 | firmware-rs/src/link.rs:119 | link::log_line, core::log::LineBuf |
| F17 | app/crates/procon-fw-core/src/bridge/mod.rs:381 | Bridge::status_push, set_state, status_tick |
| F18 | app/crates/procon-fw-core/src/bridge/send.rs:369 | Bridge::push_stats, status_tick, core::stats |
| F19 | app/crates/procon-fw-core/src/bridge/input.rs:23 | Bridge::on_input, input_pending_info, core::pace::period_update |
| F20 | app/crates/procon-fw-core/src/bridge/input.rs:23 | Bridge::on_input |
| F21 | app/crates/procon-fw-core/src/bridge/input.rs:65 | Bridge::input_snapshot, send_step |
| F22 | app/crates/procon-fw-core/src/bridge/send.rs:55 | Bridge::send_step, input_unsent_restore |
| F23 | app/crates/procon-fw-core/src/bridge/send.rs:55 | Bridge::send_step, core::report::Pro::build_full |
| F24 | app/crates/procon-fw-core/src/report.rs:266 | core::report::Pro::build_full |
| F25 | app/crates/procon-fw-core/src/bridge/send.rs:55 | Bridge::send_step, answer_get_report, core::report::Pro::elapsed_us |
| F26 | app/crates/procon-fw-core/src/bridge/events.rs:227 | Bridge::handle_output, core::report::Pro::handle_output |
| F27 | app/crates/procon-fw-core/src/bridge/events.rs:227 | Bridge::handle_output, send_neutral_rumble |
| F28 | app/crates/procon-fw-core/src/bridge/events.rs:227 | Bridge::handle_output, send_step, core::report::Pro::streaming_ready |
| F29 | app/crates/procon-fw-core/src/bridge/events.rs:227 | Bridge::handle_output |
| F30 | app/crates/procon-fw-core/src/bridge/events.rs:227 | core::spi_image, Bridge::handle_output |
| F31 | firmware-rs/src/bt/bluedroid/hidd.rs:20 | hidd.rs descriptor, 50-byte SDP strings; ffi::hid_register_app |
| F32 | app/crates/procon-fw-core/src/bridge/events.rs:17 | Bridge::on_hid_event, answer_get_report |
| F33 | app/crates/procon-fw-core/src/bridge/send.rs:55 | Bridge::send_step, Phase::Handshake, on_connected |
| F34 | app/crates/procon-fw-core/src/bridge/send.rs:55 | Bridge::send_step, core::pace |
| F35 | app/crates/procon-fw-core/src/bridge/send.rs:55 | Bridge::send_step, core::pace::Align |
| F36 | firmware-rs/src/send.rs:34 | send_task: timer + notification bound |
| F37 | app/crates/procon-fw-core/src/bridge/send.rs:55 | Bridge::send_step, send_input_report |
| F38 | app/crates/procon-fw-core/src/bridge/send.rs:293 | Bridge::note_send_result, backoff_recover, core::pace::Backoff |
| F39 | app/crates/procon-fw-core/src/bridge/events.rs:17 | Bridge::on_hid_event, SendReport, on_send_complete, note_send_result |
| F40 | app/crates/procon-fw-core/src/bridge/send.rs:237 | Bridge::send_input_report, on_send_complete, core::stats::TxQueue |
| F41 | app/crates/procon-fw-core/src/bridge/cmd.rs:44 | Bridge::on_config, backoff_reset |
| F42 | app/crates/procon-fw-core/src/bridge/events.rs:150 | Bridge::on_gap_event, ModeChange, send_step |
| F43 | app/crates/procon-fw-core/src/bridge/events.rs:227 | Bridge::handle_output, on_hid_event, start_forget, send_step |
| F44 | app/crates/procon-fw-core/src/bridge/send.rs:55 | Bridge::send_step |
| F45 | firmware-rs/src/bt/bluedroid/start.rs:54 | start: bd_addr_policy, base_mac_set |
| F46 | firmware-rs/src/bt/bluedroid/start.rs:66 | start: controller bring-up |
| F47 | firmware-rs/src/bt/bluedroid/start.rs:75 | start: Bluedroid + hook |
| F48 | firmware-rs/src/bt/bluedroid/gap.rs:13 | gap.rs; start.rs name + IO cap; ffi::gap_cb |
| F49 | firmware-rs/src/bt/bluedroid/hidd.rs:29 | hidd.rs INIT/REGISTER_APP, sdp.rs DI record |
| F50 | app/crates/procon-fw-core/src/bridge/mgr.rs:62 | mgr_poll + Esp::set_addr (nvs_store) |
| F51 | app/crates/procon-fw-core/src/bridge/mgr.rs:270 | Bridge::enforce_cod, relatch_scan_enable |
| F52 | app/crates/procon-fw-core/src/bridge/mgr.rs:27 | Bridge::mgr_poll, log_visibility, probe_controller, on_hci_result |
| F53 | app/crates/procon-fw-core/src/bridge/conn.rs:27 | Bridge::enter_pairing, enter_connecting, on_connected, on_disconnected |
| F54 | firmware-rs/components/procon_bt_shim/bt_shim.c:262 | shim (unchanged C) |
| F55 | app/crates/procon-fw-core/src/bridge/events.rs:150 | Bridge::on_gap_event, AclConnected |
| F56 | app/crates/procon-fw-core/src/bridge/events.rs:150 | Bridge::on_gap_event, AuthComplete |
| F57 | app/crates/procon-fw-core/src/bridge/conn.rs:240 | Bridge::do_connect, on_hid_event, Close, run_quirk |
| F58 | app/crates/procon-fw-core/src/bridge/events.rs:17 | Bridge::on_hid_event, Open |
| F59 | app/crates/procon-fw-core/src/bridge/events.rs:17 | Bridge::on_hid_event, SendReport, note_send_result |
| F60 | app/crates/procon-fw-core/src/bridge/sniff.rs:65 | Bridge::apply_default_link_policy |
| F61 | app/crates/procon-fw-core/src/bridge/sniff.rs:79 | Bridge::apply_peer_sniff_policy, run_quirk |
| F62 | app/crates/procon-fw-core/src/bridge/mgr.rs:27 | Bridge::mgr_poll, policy_enforce |
| F63 | app/crates/procon-fw-core/src/bridge/events.rs:150 | Bridge::on_gap_event, ModeChange, status_tick |
| F64 | app/crates/procon-fw-core/src/bridge/cmd.rs:44 | Bridge::on_config |
| F65 | app/crates/procon-fw-core/src/bridge/mgr.rs:212 | Bridge::watchdog_poll, core::watch |
| F66 | app/crates/procon-fw-core/src/bridge/sniff.rs:135 | Bridge::watch_repair |
| F67 | app/crates/procon-fw-core/src/bridge/mgr.rs:212 | Bridge::watchdog_poll, watch_disconnect |
| F68 | app/crates/procon-fw-core/src/bridge/conn.rs:240 | Bridge::do_connect, retry_delay_ms |
| F69 | app/crates/procon-fw-core/src/bridge/mgr.rs:27 | Bridge::mgr_poll |
| F70 | app/crates/procon-fw-core/src/bridge/events.rs:17 | Bridge::on_hid_event, Open, mgr_poll |
| F71 | app/crates/procon-fw-core/src/bridge/conn.rs:137 | Bridge::on_disconnected |
| F72 | app/crates/procon-fw-core/src/bridge/mgr.rs:27 | Bridge::mgr_poll |
| F73 | app/crates/procon-fw-core/src/bridge/mgr.rs:27 | Bridge::mgr_poll |
| F74 | app/crates/procon-fw-core/src/bridge/cmd.rs:21 | Bridge::on_command, start_forget, finish_forget |
| F75 | app/crates/procon-fw-core/src/bridge/events.rs:17 | Bridge::on_hid_event, VcUnplug, mgr_poll |
| F76 | app/crates/procon-fw-core/src/bridge/cmd.rs:21 | Bridge::on_command |
| F77 | app/crates/procon-fw-core/src/bridge/events.rs:227 | Bridge::handle_output |
| F78 | app/crates/procon-fw-core/src/bridge/conn.rs:58 | Bridge::on_connected |
| F79 | firmware-rs/src/platform/mod.rs:36 | Store for Esp over nvs_store; core settings policy |
| F80 | firmware-rs/src/debug_log.rs:63 | debug_log + debug_hook.c |
| F81 | app/crates/procon-fw-core/src/bridge/cmd.rs:74 | core debug-cmds; quirks.rs debug ops |
| F82 | app/crates/procon-fw-core/src/bridge/mod.rs:388 | Bridge::send_info |
