# `bridge`: the firmware state machine

The decisions of the C firmware's `bt_hid.c` as a platform-independent core (docs/V2-DESIGN.md D5, D8, 5.8, WP12).
Same tasks' worth of logic, same times, same LOG texts, no thread, no timer, no clock, no Bluetooth call of its
own: the platform (WP13: Bluedroid and ESP-IDF; here: `testkit`) implements the [`hal`](../hal.rs) traits and
calls the methods below from its tasks. Read the module docs in [`mod.rs`](mod.rs) first.

## API for the platform (WP13)

`Bridge<P: Platform>` is `const`-constructible (`Bridge::new(platform, BridgeConfig)`), so it can be a `static`.
`Platform` is a blanket trait: one type implementing `Clock + HostLink + Store + HidDevice + StackQuirks + System`.

### Events in

| Context | Method | Notes |
|---|---|---|
| boot | `load_settings()` | NVS to settings, before the link starts (F02) |
| boot | `boot()` | after the link is up: neutral RUMBLE, INFO, boot LOG, settings LOG (F04, F82, F05) |
| boot | `bt_started(&BtUp)` | after Bluedroid is enabled: creates the controller (SPI image from the address), loads the host, logs the three set-up lines |
| link RX | `on_input(&[u8; 45])`, then once per read `on_input_end()` | stores and time-stamps; the end wakes the send task |
| link RX | `on_command(u8)`, `on_config(key, value)` | |
| send task | `send_step() -> SendStep` | `Idle`: block with no timeout. `Wait { timer_us, bound_ms }`: arm the one-shot, block until it fires, a wake-up, or `bound_ms`. `Sent`: stop the timer, call again |
| BTC task | `on_hid_event(HidEvent)`, `on_gap_event(GapEvent)` | the callbacks copy the event out of the C union first |
| BTC task | `run_quirk(QuirkOp)` | the trampoline of `StackQuirks::post` (`bt_btc_run`) |
| Bluedroid HCI task (`hciT`, 2560 bytes) | `on_hci_result(opcode, status, params)` | the answer of `StackQuirks::hci_command`: queued only; the manager prints the `hci 0x.. status 0x..:` LOG line (`drain_hci_results`) |
| manager task | `mgr_poll()` | every 200 ms, or at once after `System::wake_mgr` |
| status task | `status_tick()` | every 1000 ms, also while Bluetooth failed to start (F06) |

### Actions out (through the `hal` traits)

`HostLink::send` (RUMBLE, STATUS, LOG, STATS, INFO), `Store` (`bdaddr`, `host`, `c_gap` `c_mode` `c_gyro`
`c_sniff`; written from the manager context only), `HidDevice` (`send_report`, `connect`, `disconnect`,
`virtual_cable_unplug`, `set_visibility`, `remove_all_bonds`, `set_cod`, `handshake`), `StackQuirks` (one stack
operation per method, the C shim's functions), `System` (`restart`, `delay_ms`, `wake_send`, `wake_mgr`, `trace`).

### Timers

None in the core. Times it reads: `Clock::micros()` (64 bit) and the wrapping 32-bit views. Times it decides:
the send timer (`SendStep::Wait`), the manager's 200 ms and the status task's 1 s are the platform's loops.

### State queries

`state()` (STATUS 0..4), `is_connected()`, `is_streaming()`, `is_closing()`, `is_asleep()`, `is_standby()`,
`host_present()`, `has_host()`, `host()`, `effective_gap_ms()`, `accepted_total()`, `sniff_interval()`, `player_lights()`,
`hold_until()`, `settings()`.

### Host presence and standby (after 0.4.0, not in the C firmware)

[`standby.rs`](standby.rs): the Switch is paged, and may connect, only while an INPUT frame arrived within the
`host_idle_ms` tunable (default 2000, `0` = always present). Otherwise the bridge is in standby: STATUS 0, scan mode
hidden, no paging. Pairing mode ignores it, and so does the pairing link until it has streamed once. The decisions run in
the manager (`standby_leave_poll` before the wake-up, `standby_repair_poll` after it, `standby_enter_poll` after the
disconnect request); `on_input` only wakes the manager for the first INPUT of a standby. A live link is released with
`QuirkOp::ReleaseLink` (HCI Disconnect in the stack's task) after `closing` is set, so the watchdog sleeps and the bond
stays; a link that does not drop is also closed through the HID layer (third try) and ends in a restart (10 s, or 2 s
without an ACL record). Tests: `s16_*` in `tests/sim.rs`, which run `Sim::standby()` (the real defaults); S01..S15 run
`Sim::new()` with `host_idle_ms = 0`, the 0.4.0 behaviour.

**One writer.** The manager task (core 1) is the only one that enters and leaves standby and that sets the STATUS and the
scan mode of a standby; the stack's task (core 0) only reads `standby`. `on_disconnected` of a standby resets its counters
and returns; `on_connected` of a standby (a late page answer, the Switch paging first) sets `closing` and does the ACL
disconnect itself before `connected` (it is in the task that op runs in, and a post to its own queue could block it), and
announces nothing (no STATUS 3). `RegisterApp` of a stored host with no INPUT sets
`boot_req` and wakes the manager, which enters standby. Two transitions that cross the tasks can still interleave, so
every manager pass repairs what one leaves behind: a standby whose state is not 0 or whose scan mode (`scan_state`) is not
hidden is set back; an idle firmware with a stored host, no link, not asleep, not forgetting and not in standby (it can
only be a write that landed last, `registered` is set at the end of `RegisterApp`) goes to standby or, with the PC present,
to paging; LOG `standby: idle without a reason, back to standby` marks it (never in a normal run). `tests/sim.rs` puts a
manager pass at every platform call of the stack's task while it handles a close and the registration
(`FakePlatform::set_probe`, `Sim.bridge` is an `Rc`); `standby.rs` has unit tests of the repair.

### Deviations from the sketch of design 5.8 (each forced by the C code)

- `Clock::micros()` (64 bit) is the required method; `now_us` / `now_ms` derive from it. The input freshness and
  the hold wait compare 64-bit times in the C.
- `StackQuirks` is a set of narrow methods (as `bt_btc.h`), not one `run(QuirkOp)`, so the decisions and the LOG
  lines around each stack call stay in the core. `QuirkOp` is the set of things `bt_btc_run` carries (`EnforceCod`,
  `RelatchScan` and `ProbeController` of the sketch run in the manager context and are plain calls).
- `HidDevice::set_visibility` returns a result (the C logs a failed `set_scan_mode`); `handshake`, `cod`,
  `set_cod` are added.
- `System::restart` returns (a simulation records it; the real one never does); `System` also has `delay_ms`
  (manager only), the two wake-ups and `trace`.
- The emulated controller (`Pro`) and the other shared structures sit behind `critical_section` cells, not a
  FreeRTOS mutex: nothing in the core can hold a mutex of the platform. The longest section is the report build
  (48 bytes) or an SPI read (at most 29 bytes). Design K6 lists per-structure locks as the fallback if the global
  lock shows in the wait figures.

## Inventory cross-reference (F17..F81)

Function: where the rule lives (`Bridge::` methods are in `src/bridge/`, `core::x` in a sibling module). Tests:
`tests/sim.rs` (the scenarios S01..S15 and the cross-checks), or a unit test named here. A test in this file checks
that every id F17..F81 is a row below or in the last section, and that every test named exists.

| ID | Behaviour | Function | Tests |
|---|---|---|---|
| F17 | STATUS on every change, on COMMAND 0x02, every 1 s; byte 1 = the last light byte | `Bridge::status_push`, `set_state`, `status_tick` | `s02_fresh_pairing_and_handshake`, `s01_command_status_and_unknown_command`, `s01_status_every_second_and_stats_only_while_connected` |
| F18 | STATS every 1 s in states 3 and 4, counters reset each second | `Bridge::push_stats`, `status_tick`, `core::stats` | `s03_streaming_10s_at_250hz`, `s01_status_every_second_and_stats_only_while_connected` |
| F19 | INPUT stored with a time stamp, EWMA of the period, unsent flag, counter | `Bridge::on_input`, `input_pending_info`, `core::pace::period_update` | `s03_streaming_10s_at_250hz`, `s04_a_failed_call_leaves_the_frame_unsent_so_its_wait_counts_from_arrival` |
| F20 | Wake on a button while asleep (not 0x40/0x80 of the shared byte) | `Bridge::on_input` | `s08_buttons_0x40_and_0x80_do_not_wake_but_a_button_does`, `s08_other_buttons_each_wake_the_firmware` |
| F21 | No valid INPUT for 100 ms: neutral report and the LOG on change | `Bridge::input_snapshot`, `send_step` | `s14_no_input_for_100ms_gives_a_neutral_report_and_input_again_logs_active` |
| F22 | The wait statistic counts the first report that carries a frame; unsent restored on failure or closing | `Bridge::send_step`, `input_unsent_restore` | `s04_a_failed_call_leaves_the_frame_unsent_so_its_wait_counts_from_arrival`, `s03_streaming_10s_at_250hz` |
| F23 | The 0x30 body from the newest INPUT and the clock | `Bridge::send_step`, `core::report::Pro::build_full` | `s14_no_input_for_100ms_gives_a_neutral_report_and_input_again_logs_active`, `s03_the_gyro_is_scaled_by_the_real_time_since_the_last_report` |
| F24 | IMU samples newest first | `core::report::Pro::build_full` | `s03_the_gyro_is_scaled_by_the_real_time_since_the_last_report` |
| F25 | Gyro scaling 0/1/2 by the real elapsed time, capped at 100 ms, nominal when nothing was sent | `Bridge::send_step`, `answer_get_report`, `core::report::Pro::elapsed_us` | `s03_the_gyro_is_scaled_by_the_real_time_since_the_last_report`, `s03_the_gyro_of_a_report_with_no_report_before_it_is_nominal` |
| F26 | Subcommand replies | `Bridge::handle_output`, `core::report::Pro::handle_output` | `s02_replies_are_byte_equal_to_the_frozen_c_fixtures`, `s02_fresh_pairing_and_handshake` |
| F27 | Rumble forwarded only on change; cache cleared per session and with every neutral RUMBLE | `Bridge::handle_output`, `send_neutral_rumble` | `s05_rumble_is_forwarded_on_change_only`, `s05_the_cache_is_cleared_after_a_neutral_rumble`, `s05_a_drop_sends_neutral_rumble_and_a_new_connection_forwards_again` |
| F28 | A player-light change pushes STATUS; streaming is ready on lights or 2000 ms after mode 0x30 | `Bridge::handle_output`, `send_step`, `core::report::Pro::streaming_ready` | `s02_fresh_pairing_and_handshake`, `s02_replies_are_byte_equal_to_the_frozen_c_fixtures` |
| F29 | Subcommand 0x06 arg 0 is a disconnect request (sleep) | `Bridge::handle_output` | `s08_subcommand_06_closes_disconnects_and_idles` |
| F30 | SPI image | `core::spi_image`, `Bridge::handle_output` | `s02_replies_are_byte_equal_to_the_frozen_c_fixtures` |
| F32 | GET_REPORT 0x30 answered with a full report, others with an error; SET_REPORT handled then answered | `Bridge::on_hid_event`, `answer_get_report` | `get_report_0x30_is_answered_with_a_full_report_and_others_with_an_error` |
| F33 | Handshake on a 66 ms fixed tick, first report 100 ms after OPEN | `Bridge::send_step` (`Phase::Handshake`), `on_connected` | `s02_fresh_pairing_and_handshake`, `s02_a_new_connection_resets_the_session` |
| F34 | Mode 1 on arrival with keep-alive, mode 0 fixed tick | `Bridge::send_step`, `core::pace` | `s03_streaming_10s_at_250hz`, `s03_mode_0_sends_on_a_fixed_tick_of_the_gap` |
| F35 | Arrival alignment | `Bridge::send_step`, `core::pace::Align` | `s03_streaming_10s_at_250hz` |
| F36 | The wait: timer and bounded notification wait `max(gap, wait) + 20 ms` | `Bridge::send_step` (`SendStep::Wait`) | `s03_the_wait_bound_is_max_of_gap_and_wait_plus_20ms` |
| F37 | "Last sent" stamped before the call, rolled back on failure, a failed call holds 45 ms | `Bridge::send_step`, `send_input_report` | `s04_a_failed_call_holds_45ms_and_does_not_back_off`, `s04_a_failed_call_leaves_the_frame_unsent_so_its_wait_counts_from_arrival` |
| F38 | A refused send holds 45 ms; doubling once per window; halving after 400 ms; the two LOG lines | `Bridge::note_send_result`, `backoff_recover`, `core::pace::Backoff` | `s04_refusal_spell_of_150ms_doubles_once_and_recovers_after_400ms`, `s04_a_long_spell_doubles_up_to_the_ceiling_not_per_refusal`, `s12_a_healthy_window_ends_the_spell` |
| F39 | A refused 0x21 reply holds, only 0x30 drives the back-off; report type 0 events advance the queue | `Bridge::on_hid_event` (`SendReport`), `on_send_complete`, `note_send_result` | `a_refused_0x21_reply_holds_reports_but_does_not_back_off`, `s04_a_refusal_event_of_type_0_counts_in_stats_but_does_not_back_off` |
| F40 | Call/event pairing queue: capacity 16, unpush on failure, reset per connection | `Bridge::send_input_report`, `on_send_complete`, `core::stats::TxQueue` | `s04_stats_pair_each_call_with_its_event`, `s04_a_failed_call_holds_45ms_and_does_not_back_off` |
| F41 | A CONFIG of the gap (or reset) ends the back-off; any CONFIG wakes the send task | `Bridge::on_config`, `backoff_reset` | `s06_a_gap_or_reset_config_ends_the_backoff_and_any_config_wakes_the_send_task` |
| F42 | Sniff pause: the first sniff entry before streaming holds 250 ms, one LOG line | `Bridge::on_gap_event` (`ModeChange`), `send_step` | `s07_the_first_sniff_entry_before_streaming_holds_reports_for_250ms_once` |
| F43 | Closing flag: no 0x30 from then on, cleared at the next connection | `Bridge::handle_output`, `on_hid_event`, `start_forget`, `send_step` | `s08_subcommand_06_closes_disconnects_and_idles`, `s08_closing_is_set_by_the_request_itself_before_the_manager_runs`, `closed_link_events_stop_the_stream_even_before_the_drop`, `s10_forget_clears_the_host_unplugs_removes_bonds_and_pairs` |
| F44 | Streaming start: state 4, strikes 0, enforcer armed, policy posted, the LOG line | `Bridge::send_step` | `s02_fresh_pairing_and_handshake`, `s07_sniff_is_allowed_at_setup_and_cleared_only_once_streaming_runs` |
| F45 | Our BD address, the `bd addr` LOG line, INFO with the stored address before Bluetooth | `Bridge::bt_started`, `send_info`, `core::identity::bd_addr_policy` | `s01_boot_without_host_pairs_and_scans_discoverable`, `s01_boot_with_stored_host_reconnects_connectable` |
| F46 | The `bt: sleep_disable ..., tx power set ...` line | `Bridge::bt_started` | `s01_boot_without_host_pairs_and_scans_discoverable` |
| F47 | The `auth-complete hook ...` line | `Bridge::bt_started` | `s01_boot_without_host_pairs_and_scans_discoverable` |
| F49 | After the HID app registered: the link policy, then the stored host or pairing | `Bridge::on_hid_event` (`RegisterApp`), `apply_default_link_policy` | `s01_boot_without_host_pairs_and_scans_discoverable`, `s01_boot_with_stored_host_reconnects_connectable` |
| F50 | The host written to NVS on the first connection to a new host, by the manager | `Bridge::on_connected`, `mgr_poll` | `s10_the_host_is_saved_on_the_first_connection_by_the_manager` |
| F51 | CoD enforced every 200 ms, rewritten, LOG once, scan relatched 150 ms later | `Bridge::enforce_cod`, `relatch_scan_enable` | `s09_a_cod_without_the_limited_bit_is_rewritten_and_the_scan_relatched`, `s09_a_failed_rewrite_is_logged_every_time_and_a_failed_cycle_says_so` |
| F52 | 500 ms after entering pairing: class of device, address, BTM view, HCI probes 40 ms apart | `Bridge::mgr_poll`, `log_visibility`, `probe_controller`, `on_hci_result`, `drain_hci_results` | `s09_pairing_probes_the_controller_500ms_after_entering_pairing` |
| F53 | Scan modes per state | `Bridge::enter_pairing`, `enter_connecting`, `on_connected`, `on_disconnected` | `s01_boot_without_host_pairs_and_scans_discoverable`, `s08_subcommand_06_closes_disconnects_and_idles`, `s08_a_wake_that_the_switch_does_not_answer_gives_up_after_30s` |
| F55 | Re-auth race, stored host: the link is marked authenticated; a stranger keeps the full check | `Bridge::on_gap_event` (`AclConnected`) | `s11_a_reconnecting_stored_host_is_marked_authenticated_a_stranger_is_not` |
| F56 | Three failed authentications in a row against the stored host: forget | `Bridge::on_gap_event` (`AuthComplete`) | `s10_three_failed_authentications_against_the_stored_host_forget_it` |
| F57 | HID flags reset when a link closes and queued before every connect | `Bridge::do_connect`, `on_hid_event` (`Close`), `run_quirk` | `s11_the_hid_flags_are_reset_in_the_stack_task_before_every_connect_call`, `s11_a_closed_link_resets_the_flags_and_open_clears_a_stale_congested_flag` |
| F58 | A stale congested flag cleared at OPEN, with a LOG line | `Bridge::on_hid_event` (`Open`) | `s11_a_closed_link_resets_the_flags_and_open_clears_a_stale_congested_flag` |
| F59 | Refusal detail (status, reason, type) for the LOG line | `Bridge::on_hid_event` (`SendReport`), `note_send_result` | `s04_refusal_spell_of_150ms_doubles_once_and_recovers_after_400ms` |
| F60 | Sniff at set-up: the default policy always allows it | `Bridge::apply_default_link_policy` | `s07_sniff_is_allowed_at_setup_and_cleared_only_once_streaming_runs` |
| F61 | Sniff after streaming: cleared on the live link with key 0x04 = 0, allowed again with 1 | `Bridge::apply_peer_sniff_policy`, `run_quirk` | `s07_sniff_is_allowed_at_setup_and_cleared_only_once_streaming_runs`, `s06_a_sniff_config_posts_the_policy_change_to_the_stack_task` |
| F62 | pm_pend fix: every 400 ms while in sniff although refused, ten LOG tries, the BTC operation | `Bridge::mgr_poll`, `policy_enforce` | `s07_enforcer_posts_every_400ms_while_the_link_is_in_sniff_and_logs_ten_tries`, `s07_enforcement_failures_are_logged_and_the_link_mode_line_is_once_a_second`, `s07_with_key_04_set_sniff_stays_allowed_and_is_never_enforced` |
| F63 | Mode change: sniff interval, entry count, "forced" flag, the once-a-second link-mode line | `Bridge::on_gap_event` (`ModeChange`), `status_tick` | `s07_enforcement_failures_are_logged_and_the_link_mode_line_is_once_a_second`, `s07_the_link_mode_line_without_the_forced_suffix` |
| F64 | CONFIG 0x04 / 0xFF posts the policy change; the failure line. Never posted while Bluetooth is not up (before `bt_started`, or after a failed start): there is no stack task, posting would abort | `Bridge::on_config`, `post_quirk`, `bt_is_up` | `s06_a_sniff_config_posts_the_policy_change_to_the_stack_task`, `s06_a_sniff_or_reset_config_before_bluetooth_is_up_is_not_posted` |
| F65 | Stuck-link watchdog: 1.5 / 2.5 / 4.5 s, polled every 200 ms, epoch per connection, linked = connected and not closing, forgetting or asleep | `Bridge::watchdog_poll`, `core::watch` | `s12_stuck_link_repairs_at_1_5s_disconnects_at_2_5s_restarts_at_4_5s`, `s12_a_healthy_window_ends_the_spell`, `s12_the_watchdog_sleeps_while_closing_forgetting_or_asleep` |
| F66 | The repair and its three diagnostic LOG lines | `Bridge::watch_repair` | `s12_stuck_link_repairs_at_1_5s_disconnects_at_2_5s_restarts_at_4_5s` |
| F67 | Disconnect stage; the second strike without streaming restarts; the restart waits 100 ms after the neutral RUMBLE | `Bridge::watchdog_poll`, `watch_disconnect` | `s12_stuck_link_repairs_at_1_5s_disconnects_at_2_5s_restarts_at_4_5s`, `s12_the_second_strike_without_streaming_between_restarts_at_once`, `s12_streaming_between_the_drops_resets_the_strike_count` |
| F68 | Connect: in-flight flag, HID flag reset queued first; retry after 1.5 s (fewer than 2 failures), 3 s (fewer than 5), else 5 s | `Bridge::do_connect`, `retry_delay_ms` | `s13_the_retry_delay_function`, `s13_failed_attempts_retry_after_1_5_3_3_3_5_5_s`, `s13_a_connect_call_that_fails_at_the_call_retries_with_the_same_delays` |
| F69 | A connect stuck 12 s counts as a failure | `Bridge::mgr_poll` | `s13_a_connect_stuck_for_12s_counts_as_a_failure_and_retries` |
| F70 | BUSY counted, five in a row restart; first 3 and every 10th `connect failed`; a non-BUSY result resets the count | `Bridge::on_hid_event` (`Open`), `mgr_poll` | `s13_five_busy_results_in_a_row_restart_the_firmware`, `s13_a_non_busy_result_breaks_the_run`, `s13_failed_attempts_retry_after_1_5_3_3_3_5_5_s` |
| F71 | Disconnected: neutral RUMBLE if it was connected, duplicates ignored, sleep path, reconnect after 1 s or the retry delay, pairing without a host | `Bridge::on_disconnected` | `s08_a_plain_drop_reconnects_after_one_second`, `s08_subcommand_06_closes_disconnects_and_idles`, `s13_a_duplicate_failure_event_counts_once`, `s05_a_drop_sends_neutral_rumble_and_a_new_connection_forwards_again` |
| F72 | Wake on a button while asleep; give up after 30 s | `Bridge::mgr_poll` | `s08_buttons_0x40_and_0x80_do_not_wake_but_a_button_does`, `s08_a_wake_that_the_switch_does_not_answer_gives_up_after_30s` |
| F73 | Disconnect request: closing, then disconnect; on failure resume | `Bridge::mgr_poll` | `s08_subcommand_06_closes_disconnects_and_idles`, `s08_a_failed_disconnect_call_resumes_the_stream` |
| F74 | Forget: ignored while running, host and NVS cleared, neutral RUMBLE, closing, unplug, bonds removed, pairing; failure or 3 s: restart | `Bridge::on_command`, `start_forget`, `finish_forget` | `s10_forget_clears_the_host_unplugs_removes_bonds_and_pairs`, `s10_a_forget_command_during_a_forget_is_ignored`, `s10_an_unplug_that_does_not_complete_restarts_after_3s`, `s10_an_unplug_call_that_fails_restarts_at_once` |
| F75 | VC unplug from the Switch: erase the host, neutral RUMBLE, pairing | `Bridge::on_hid_event` (`VcUnplug`), `mgr_poll` | `s10_the_switch_removing_us_erases_the_host_and_pairs` |
| F76 | COMMAND 0x02 gives STATUS; an unknown command is logged | `Bridge::on_command` | `s01_command_status_and_unknown_command` |
| F77 | Subcommand log: the first 40 per connection | `Bridge::handle_output` | `s02_only_the_first_40_subcommands_of_a_connection_are_logged`, `s02_fresh_pairing_and_handshake` |
| F78 | `on_connected` resets session, counters, back-off, period, sniff counters, queue, stats, hold, epoch, scan mode, then state 3 | `Bridge::on_connected` | `s02_a_new_connection_resets_the_session`, `s02_fresh_pairing_and_handshake` |
| F79 | CONFIG checked against ranges, exact `cfg` LOG texts, NVS keys, saved mask, persisted from the manager only | `Bridge::on_config`, `mgr_poll`, `core::settings`, `core::rtcfg` | `s06_config_replies_ranges_reset_and_nvs_from_the_manager_only` |
| F81 | Debug commands 0x70..0x77 (feature `debug-cmds`) | `Bridge::debug_command`, `stress_poll`, `run_quirk` | `debug_commands_0x70_to_0x77` |

Also from the C, not an inventory id: INFO on COMMAND 0x03 (F82): `Bridge::send_info`, test
`s15_command_03_sends_info_byte_equal_to_section_4_4`.

## Sniff, key 0x04 = 2 "auto" (after 0.5.0, not in the C firmware)

[`sniff.rs`](sniff.rs). Key 0x04 = 0 is F61/F62 (always active), 1 allows sniff, **2 is auto and the default since 0.5.1**. While
streaming, auto accepts a sniff of `sniff_auto_min_slots` (16) slots or more for the rest of the link (`sniff_mode_changed`, from the
`ModeChange` event: the clear of the policy is undone, the manager's enforcer is quiet, nothing is forced active) and refuses a shorter
one like 0. Safety net (`sniff_acl_ended`, from `AclDisconnected`): `sniff_strikes` (2) links the Switch ended with 0x113 within
`sniff_drop_window_ms` (10 s) of a refused sniff, inside `sniff_strike_span_ms` (60 s), make `sniff_learned`: no clear on any following
link. It is forgotten (`sniff_forget`) in standby, by a CONFIG of key 0x04 / 0xFF and after a restart (RAM only), and by the manager
(`sniff_auto_poll`) once the learned link ran active while streaming for `sniff_active_hold_ms` (30 s). The decisions are logged once
per change. Tests: `s17_*` in `tests/sim.rs` (they run `Sim::auto()`; S01..S15 run key 0x04 = 0, `test_config`), the golden record
of the new range is `tests/golden/sniff_auto_rtcfg.json`.

Added after the first hardware test with headphones (`s18_*`, logs of 2026-12-02 18:31..18:33Z): `sniff_refused` also reads the link's
current interval, so a CONFIG that makes auto the key on a link already in an 18 or 24 slot sniff (`sniff_config_changed`, RX task, flags
and LOG only) accepts it instead of clearing the policy and enforcing; with sniff allowed (keys 1 and 2, not refused) `apply_peer_sniff_policy`
also calls `StackQuirks::pm_quiet` (BTA's own power manager makes no mode change; once per link and after every allow); reports follow the
sniff interval (`sniff_pace_ms` in `send_pass`: the interval in ms, kept `sniff_pace_hold_ms` after the link left sniff, key 0 never); the
manager restarts at the disconnect stage when the controller holds every ACL buffer of the link (`controller_wedged`, the HCI disconnect
is never answered then).

| Rule | Function | Tests |
|---|---|---|
| a long sniff is accepted, a short one refused | `Bridge::sniff_mode_changed`, `sniff_refused` | `s17_auto_accepts_a_24_slot_sniff_that_comes_after_streaming_started`, `s17_auto_never_clears_when_the_24_slot_sniff_comes_before_streaming`, `s17_auto_still_clears_an_8_slot_sniff_like_key_0`, `s17_the_threshold_is_in_slots_15_is_refused_16_is_accepted` |
| key 0 and key 1 as before | `Bridge::sniff_refused` | `s17_key_0_keeps_todays_behaviour_for_a_24_slot_sniff`, `s17_key_1_allows_every_sniff_and_makes_no_decision` |
| the Switch leaves sniff: active again, never pushed back | `Bridge::sniff_mode_changed` | `s17_the_switch_leaving_sniff_runs_active_again_and_is_never_pushed_back`, `s17_each_link_decides_again` |
| two drops after a refused sniff: accept | `Bridge::sniff_acl_ended` | `s17_two_drops_after_a_refused_sniff_teach_auto_to_accept_sniff`, `s17_a_drop_that_the_refusal_did_not_cause_is_not_counted`, `s17_strikes_more_than_60_s_apart_do_not_add_up` |
| back to enforcing | `Bridge::sniff_forget`, `sniff_auto_poll` | `s17_a_learned_link_the_switch_holds_active_for_30_s_enforces_active_mode_again`, `s17_a_learned_link_that_never_sniffs_gets_enforcement_back_after_30_s`, `s17_a_config_of_key_4_or_0xff_forgets_what_auto_learned`, `s17_standby_forgets_what_auto_learned`, `s17_a_new_firmware_starts_without_having_learned_anything` |
| a CONFIG to auto judges a link that already sniffs long | `Bridge::sniff_config_changed`, `sniff_refused` | `s18_a_config_to_auto_on_a_link_that_already_sniffs_18_slots_accepts_it`, `s18_a_config_to_auto_on_a_link_that_sniffs_8_slots_still_refuses_it`, `s18_a_long_sniff_during_a_refusal_in_progress_ends_the_enforcement` |
| the 8 slot sniff of an accepted or learned link is kept | `Bridge::sniff_decide`, `sniff_refused` | `s18_an_8_slot_sniff_on_an_accepted_link_is_not_refused`, `s18_an_8_slot_sniff_on_a_learned_link_is_not_refused`, `s18_the_acceptance_before_streaming_survives_the_streaming_start_and_a_key_toggle` |
| BTA's power manager kept out of an allowed link | `Bridge::apply_peer_sniff_policy`, `StackQuirks::pm_quiet` | `s18_the_power_manager_of_the_stack_is_kept_out_of_an_allowed_link` |
| reports follow the sniff interval | `Bridge::sniff_pace_ms`, `sniff_pace_hold`, `send_pass` | `s18_reports_follow_the_sniff_interval_and_the_pace_is_kept_for_a_second_after_it`, `s18_key_0_is_not_paced` |
| a wedged controller restarts at 2.5 s | `Bridge::watchdog_poll`, `controller_wedged` | `s18_a_link_whose_controller_returns_no_packet_restarts_at_2_5s_without_the_futile_drop`, `s18_a_window_that_is_not_full_of_this_link_keeps_the_normal_escalation` |

## Platform-only ids

The ids with no decision in the core. The platform does them (WP13, design 3.3, 3.4):

- **F31** the 170-byte HID descriptor and the 50-byte SDP strings are in `core::identity` (tested there); registering
  them with the stack is `fw::bt::hidd`.
- **F48** the GAP callback registration, the device name, the SSP IO capability, the confirm and PIN replies.
- **F54** the re-auth race wrapper around BTM's authentication-complete callback: the C shim, unchanged.
- **F80** the debug build's `esp_log` hook and its drain task.

## Where the simulation is

`testkit` (feature `testkit`, on for `cargo test`): `FakeClock`, `FakeHost`, `FakeStack`, `FakeSwitch`, `FakePlatform`,
and `Sim`, the scheduler that plays the send, manager and status tasks and the timer on a virtual clock. The
scenarios are `tests/sim.rs`; their table is in the work package report.
