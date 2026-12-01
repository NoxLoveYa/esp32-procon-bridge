# Unity to Rust test map

Every case of the C firmware's Unity suites (`firmware/test/**`, the Unity suites of the PlatformIO native environment; the C firmware was removed in
0.4.0 and its cases are frozen in `tests/unity_tests.txt`) next to the Rust test that ports it (docs/V2-DESIGN.md 3.12.1). A Rust test keeps the Unity name in snake case without the `test_` prefix, in the
module named in the table. Asserted values are copied from the C test, never recomputed.

Work packages fill the map in parts: WP2 (frame parser, in `procon-protocol`), WP5 (the four suites that follow it, plus
the INFO suite that WP6 added), WP10 (pace, and the test `unity_map_complete` that reads every case of `tests/unity_tests.txt` and fails on a name that
has no row here). A row is `| `test_name` | `rust::path` |`.

| Suite | Cases | Rust home | Package |
|---|---|---|---|
| `test_frame_parser.c` | 18 | `procon-protocol` `esp_parser::tests` | WP2 |
| `test_info.c` | 13 | `procon-protocol` `info::tests`, `procon-fw-core` `info::tests` | suite by WP6, mapped by WP5 |
| `test_link_watch.c` | 10 | `procon-fw-core` `watch::tests` | WP5 |
| `test_pace.c` | 47 | `procon-fw-core` `pace::tests` | WP10 |
| `test_pro_report.c` | 40 | `procon-fw-core` `report::tests` (34), `spi_image::tests` (6) | WP5 |
| `test_rt_config.c` | 9 | `procon-fw-core` `rtcfg::tests` | WP5 |
| `test_stats.c` | 13 | `procon-fw-core` `stats::tests` | WP5 |
| **Total** | **150** | | the 137 of the design plus the 13 INFO cases of firmware 0.3.0 |

## test_rt_config.c (9)

| Unity test | Rust test |
|---|---|
| `test_defaults_come_from_config_h` | `procon-fw-core` `rtcfg::tests::defaults_come_from_config_h` |
| `test_min_gap_range_is_1_to_100` | `procon-fw-core` `rtcfg::tests::min_gap_range_is_1_to_100` |
| `test_enum_keys_ranges` | `procon-fw-core` `rtcfg::tests::enum_keys_ranges` |
| `test_unknown_keys_are_invalid` | `procon-fw-core` `rtcfg::tests::unknown_keys_are_invalid` |
| `test_apply_sets_each_key` | `procon-fw-core` `rtcfg::tests::apply_sets_each_key` |
| `test_apply_rejects_out_of_range_and_leaves_everything` | `procon-fw-core` `rtcfg::tests::apply_rejects_out_of_range_and_leaves_everything` |
| `test_reset_restores_every_default_and_ignores_value` | `procon-fw-core` `rtcfg::tests::reset_restores_every_default_and_ignores_value` |
| `test_get_reads_back_each_key` | `procon-fw-core` `rtcfg::tests::get_reads_back_each_key` |
| `test_sanitize_replaces_only_the_bad_fields` | `procon-fw-core` `rtcfg::tests::sanitize_replaces_only_the_bad_fields` |

## test_pro_report.c (40)

The six cases that read the SPI image directly are in `spi_image::tests`; the four that read it through subcommand 0x10 (`spi_read_*`, `spi_write_is_refused`) are in `report::tests`.

| Unity test | Rust test |
|---|---|
| `test_neutral_input` | `procon-fw-core` `report::tests::neutral_input` |
| `test_full_report_layout` | `procon-fw-core` `report::tests::full_report_layout` |
| `test_full_report_zero_imu_until_enabled` | `procon-fw-core` `report::tests::full_report_zero_imu_until_enabled` |
| `test_report_imu_sample_order` | `procon-fw-core` `report::tests::report_imu_sample_order` |
| `test_report_gyro_scaled_when_interval_is_stretched` | `procon-fw-core` `report::tests::report_gyro_scaled_when_interval_is_stretched` |
| `test_report_gyro_not_scaled_at_or_below_15ms` | `procon-fw-core` `report::tests::report_gyro_not_scaled_at_or_below_15ms` |
| `test_report_gyro_scaling_saturates_and_handles_negatives` | `procon-fw-core` `report::tests::report_gyro_scaling_saturates_and_handles_negatives` |
| `test_report_neutral_imu_is_unchanged_by_scaling` | `procon-fw-core` `report::tests::report_neutral_imu_is_unchanged_by_scaling` |
| `test_elapsed_ms_is_real_time_since_last_send_capped` | `procon-fw-core` `report::tests::elapsed_ms_is_real_time_since_last_send_capped` |
| `test_gyro_mode0_never_scales` | `procon-fw-core` `report::tests::gyro_mode0_never_scales` |
| `test_gyro_mode1_scales_up_only_above_15ms` | `procon-fw-core` `report::tests::gyro_mode1_scales_up_only_above_15ms` |
| `test_gyro_mode2_always_scales_both_ways` | `procon-fw-core` `report::tests::gyro_mode2_always_scales_both_ways` |
| `test_gyro_modes_never_touch_accel_and_neutral_stays_neutral` | `procon-fw-core` `report::tests::gyro_modes_never_touch_accel_and_neutral_stays_neutral` |
| `test_gyro_saturates_in_always_mode` | `procon-fw-core` `report::tests::gyro_saturates_in_always_mode` |
| `test_device_info` | `procon-fw-core` `report::tests::device_info` |
| `test_reply_carries_current_input` | `procon-fw-core` `report::tests::reply_carries_current_input` |
| `test_shipment_and_other_plain_acks` | `procon-fw-core` `report::tests::shipment_and_other_plain_acks` |
| `test_unknown_subcommand_gets_generic_ack` | `procon-fw-core` `report::tests::unknown_subcommand_gets_generic_ack` |
| `test_trigger_times` | `procon-fw-core` `report::tests::trigger_times` |
| `test_nfc_ir_config_and_state` | `procon-fw-core` `report::tests::nfc_ir_config_and_state` |
| `test_spi_read_reply_format` | `procon-fw-core` `report::tests::spi_read_reply_format` |
| `test_spi_read_size_is_clamped` | `procon-fw-core` `report::tests::spi_read_size_is_clamped` |
| `test_spi_read_truncated_args_get_generic_ack` | `procon-fw-core` `report::tests::spi_read_truncated_args_get_generic_ack` |
| `test_spi_write_is_refused` | `procon-fw-core` `report::tests::spi_write_is_refused` |
| `test_spi_serial_is_ascii` | `procon-fw-core` `spi_image::tests::spi_serial_is_ascii` |
| `test_spi_device_type_and_color_flag` | `procon-fw-core` `spi_image::tests::spi_device_type_and_color_flag` |
| `test_spi_stick_calibration_is_centered_and_passes_switch_sanity_check` | `procon-fw-core` `spi_image::tests::spi_stick_calibration_is_centered_and_passes_switch_sanity_check` |
| `test_spi_user_calibration_is_absent` | `procon-fw-core` `spi_image::tests::spi_user_calibration_is_absent` |
| `test_spi_unmapped_reads_ff_and_oversize_is_clamped` | `procon-fw-core` `spi_image::tests::spi_unmapped_reads_ff_and_oversize_is_clamped` |
| `test_spi_imu_calibration_scale_and_horizontal_offsets` | `procon-fw-core` `spi_image::tests::spi_imu_calibration_scale_and_horizontal_offsets` |
| `test_input_mode_and_streaming_ready` | `procon-fw-core` `report::tests::input_mode_and_streaming_ready` |
| `test_streaming_ready_fallback_timeout` | `procon-fw-core` `report::tests::streaming_ready_fallback_timeout` |
| `test_other_input_modes_do_not_start_streaming` | `procon-fw-core` `report::tests::other_input_modes_do_not_start_streaming` |
| `test_player_lights_roundtrip` | `procon-fw-core` `report::tests::player_lights_roundtrip` |
| `test_vibration_and_imu_flags` | `procon-fw-core` `report::tests::vibration_and_imu_flags` |
| `test_hci_disconnect_request` | `procon-fw-core` `report::tests::hci_disconnect_request` |
| `test_bluetooth_pairing_subcommand` | `procon-fw-core` `report::tests::bluetooth_pairing_subcommand` |
| `test_rumble_reported_on_change_only` | `procon-fw-core` `report::tests::rumble_reported_on_change_only` |
| `test_rumble_only_report_0x10` | `procon-fw-core` `report::tests::rumble_only_report_0x10` |
| `test_short_or_foreign_reports_are_ignored` | `procon-fw-core` `report::tests::short_or_foreign_reports_are_ignored` |

## test_stats.c (13)

The three cases that went through `frame_parser` (`stats_frame_encoding`, `parser_accepts_ping_and_config_with_exact_lengths`, `parser_still_rejects_esp_to_pc_types`) use `procon_protocol::{encode_frame, EspParser}`.

| Unity test | Rust test |
|---|---|
| `test_payload_length_matches_protocol` | `procon-fw-core` `stats::tests::payload_length_matches_protocol` |
| `test_empty_second_packs_zero_counters_and_the_context` | `procon-fw-core` `stats::tests::empty_second_packs_zero_counters_and_the_context` |
| `test_every_field_lands_at_its_offset_little_endian` | `procon-fw-core` `stats::tests::every_field_lands_at_its_offset_little_endian` |
| `test_average_rounds_down_and_uses_64_bit_sums` | `procon-fw-core` `stats::tests::average_rounds_down_and_uses_64_bit_sums` |
| `test_fields_saturate_at_u16` | `procon-fw-core` `stats::tests::fields_saturate_at_u16` |
| `test_max_keeps_the_largest_and_pack_does_not_reset` | `procon-fw-core` `stats::tests::max_keeps_the_largest_and_pack_does_not_reset` |
| `test_txq_pairs_events_with_calls_in_order` | `procon-fw-core` `stats::tests::txq_pairs_events_with_calls_in_order` |
| `test_txq_unpush_takes_back_the_newest_only` | `procon-fw-core` `stats::tests::txq_unpush_takes_back_the_newest_only` |
| `test_txq_full_drops_the_oldest` | `procon-fw-core` `stats::tests::txq_full_drops_the_oldest` |
| `test_txq_wraps_around_the_ring` | `procon-fw-core` `stats::tests::txq_wraps_around_the_ring` |
| `test_stats_frame_encoding` | `procon-fw-core` `stats::tests::stats_frame_encoding` |
| `test_parser_accepts_ping_and_config_with_exact_lengths` | `procon-fw-core` `stats::tests::parser_accepts_ping_and_config_with_exact_lengths` |
| `test_parser_still_rejects_esp_to_pc_types` | `procon-fw-core` `stats::tests::parser_still_rejects_esp_to_pc_types` |

## test_link_watch.c (10)

| Unity test | Rust test |
|---|---|
| `test_a_working_stream_keeps_the_watchdog_quiet` | `procon-fw-core` `watch::tests::a_working_stream_keeps_the_watchdog_quiet` |
| `test_the_handshake_pace_is_healthy` | `procon-fw-core` `watch::tests::the_handshake_pace_is_healthy` |
| `test_no_progress_escalates_through_the_stages_once_each` | `procon-fw-core` `watch::tests::no_progress_escalates_through_the_stages_once_each` |
| `test_a_trickle_is_not_progress` | `procon-fw-core` `watch::tests::a_trickle_is_not_progress` |
| `test_a_late_poll_skips_to_the_stage_that_is_due` | `procon-fw-core` `watch::tests::a_late_poll_skips_to_the_stage_that_is_due` |
| `test_repair_that_works_ends_the_spell` | `procon-fw-core` `watch::tests::repair_that_works_ends_the_spell` |
| `test_not_linked_sleeps_and_restarts_the_spell` | `procon-fw-core` `watch::tests::not_linked_sleeps_and_restarts_the_spell` |
| `test_works_across_the_clock_wrap` | `procon-fw-core` `watch::tests::works_across_the_clock_wrap` |
| `test_accepted_counter_wrap_is_harmless` | `procon-fw-core` `watch::tests::accepted_counter_wrap_is_harmless` |
| `test_handshake_pauses_are_shorter_than_the_repair_time` | `procon-fw-core` `watch::tests::handshake_pauses_are_shorter_than_the_repair_time` |

## test_frame_parser.c (18)

Ported by WP2 (`procon-protocol`), same names.

| Unity test | Rust test |
|---|---|
| `test_crc8_check_value` | `procon-protocol` `esp_parser::tests::crc8_check_value` |
| `test_encode_layout` | `procon-protocol` `esp_parser::tests::encode_layout` |
| `test_valid_input_frame` | `procon-protocol` `esp_parser::tests::valid_input_frame` |
| `test_command_frame` | `procon-protocol` `esp_parser::tests::command_frame` |
| `test_byte_at_a_time` | `procon-protocol` `esp_parser::tests::byte_at_a_time` |
| `test_back_to_back_frames` | `procon-protocol` `esp_parser::tests::back_to_back_frames` |
| `test_boot_rom_text_before_frame` | `procon-protocol` `esp_parser::tests::boot_rom_text_before_frame` |
| `test_garbage_between_frames` | `procon-protocol` `esp_parser::tests::garbage_between_frames` |
| `test_bad_crc_dropped_then_recovers` | `procon-protocol` `esp_parser::tests::bad_crc_dropped_then_recovers` |
| `test_corrupt_payload_byte_dropped` | `procon-protocol` `esp_parser::tests::corrupt_payload_byte_dropped` |
| `test_real_frame_hidden_inside_false_sync` | `procon-protocol` `esp_parser::tests::real_frame_hidden_inside_false_sync` |
| `test_false_sync_with_short_candidate` | `procon-protocol` `esp_parser::tests::false_sync_with_short_candidate` |
| `test_unknown_type_dropped` | `procon-protocol` `esp_parser::tests::unknown_type_dropped` |
| `test_esp_to_pc_types_are_not_accepted` | `procon-protocol` `esp_parser::tests::esp_to_pc_types_are_not_accepted` |
| `test_wrong_length_for_type_dropped` | `procon-protocol` `esp_parser::tests::wrong_length_for_type_dropped` |
| `test_stalled_partial_frame_is_discarded` | `procon-protocol` `esp_parser::tests::stalled_partial_frame_is_discarded` |
| `test_tick_does_not_touch_idle_or_fresh_parser` | `procon-protocol` `esp_parser::tests::tick_does_not_touch_idle_or_fresh_parser` |
| `test_fuzz_frames_survive_random_garbage` | `procon-protocol` `esp_parser::tests::fuzz_frames_survive_random_garbage` |

## test_info.c (13)

Added by WP6 with the INFO frame of the C firmware. INFO packing lives in `procon-protocol` (`info.rs`, WP2), so each case maps to the existing test there, plus the `procon-fw-core` test of the firmware identity where one fits. Two cases test the C build and have no Rust twin; the reason is in the row. Until the C firmware was removed, `c_parity::info_pack_matches_encode_info` also ran `info_pack` (`info.c`) and `procon_protocol::info_payload` on 10,000 random inputs, valid and invalid, and compared the bytes and the refusals; the stored result is `tests/golden/c_parity_info.json`.

| Unity test | Rust test |
|---|---|
| `test_c_example_frame_is_byte_exact` | `procon-protocol` `info::tests::c_example_frame_encodes_byte_exact`; `procon-fw-core` `info::tests::the_c_identity_encodes_the_documented_frame` |
| `test_rust_example_frame_is_byte_exact` | `procon-protocol` `info::tests::rust_example_frame_encodes_byte_exact`; `procon-fw-core` `info::tests::the_rust_identity_encodes_the_documented_frame` |
| `test_a_null_build_tag_is_an_empty_one` | none (C only): a Rust `&str` is never null; the empty tag is `procon-protocol` `info::tests::c_example_frame_encodes_byte_exact` (tag `""`) |
| `test_payload_fields_sit_at_the_documented_offsets` | `procon-protocol` `info::tests::example_fields_read_as_documented`, `info::tests::flags_and_capability_bits` |
| `test_the_protocol_revision_is_two` | `procon-protocol` `info::tests::example_fields_read_as_documented` (protocol 2), `info::tests::command_info_frame_is_the_documented_six_bytes` (`CMD_INFO` 0x03) |
| `test_the_frame_crc_covers_type_len_and_payload` | `procon-protocol` `info::tests::rust_example_frame_encodes_byte_exact` (CRC byte 0x7A), `info::tests::example_frames_parse_back` (the decoder checks the CRC) |
| `test_a_board_id_of_32_bytes_and_a_tag_of_32_bytes_fit` | `procon-protocol` `info::tests::longest_info_fits_the_documented_maximum` |
| `test_bad_board_ids_are_refused` | `procon-protocol` `info::tests::encoder_rejects_what_the_spec_forbids` |
| `test_bad_build_tags_are_refused` | `procon-protocol` `info::tests::encoder_rejects_what_the_spec_forbids` |
| `test_reserved_flag_and_capability_bits_are_refused` | `procon-protocol` `info::tests::encoder_rejects_what_the_spec_forbids` |
| `test_the_build_identity_packs_into_a_valid_info` | none (C only): it checks the macros of `info.h` (`INFO_FW_*`, `PROCON_BOARD_ID`). The Rust version comes from the crate version (`procon-fw-core` `info::tests::versions_parse_at_compile_time`), the board id from `board.toml` (WP9 `build.rs`) |
| `test_command_info_frame_is_the_documented_six_bytes` | `procon-protocol` `info::tests::command_info_frame_is_the_documented_six_bytes` |
| `test_the_firmware_parser_delivers_command_info` | `procon-fw-core` `info::tests::the_firmware_parser_delivers_command_info`; `procon-protocol` `esp_parser::tests::command_frame` |

## test_pace.c (47)

Ported by WP10 (`pace.rs`). The alignment simulation (`test_simulation_*`) is the C one line for line: same xorshift generator, same 1 us steps, so the Rust runs give the same numbers.

| Unity test | Rust test |
|---|---|
| `test_gap_wait_counts_down_to_zero` | `procon-fw-core` `pace::tests::gap_wait_counts_down_to_zero` |
| `test_gap_wait_nothing_sent_yet_goes_now` | `procon-fw-core` `pace::tests::gap_wait_nothing_sent_yet_goes_now` |
| `test_gap_wait_survives_clock_wrap` | `procon-fw-core` `pace::tests::gap_wait_survives_clock_wrap` |
| `test_gap_wait_last_send_ahead_of_now_does_not_block` | `procon-fw-core` `pace::tests::gap_wait_last_send_ahead_of_now_does_not_block` |
| `test_gap_wait_follows_the_configured_gap` | `procon-fw-core` `pace::tests::gap_wait_follows_the_configured_gap` |
| `test_arrival_pending_frame_goes_when_gap_ends` | `procon-fw-core` `pace::tests::arrival_pending_frame_goes_when_gap_ends` |
| `test_arrival_keepalive_waits_longer_than_the_gap` | `procon-fw-core` `pace::tests::arrival_keepalive_waits_longer_than_the_gap` |
| `test_arrival_keepalive_never_sooner_than_the_gap` | `procon-fw-core` `pace::tests::arrival_keepalive_never_sooner_than_the_gap` |
| `test_arrival_first_send_after_connect_is_immediate` | `procon-fw-core` `pace::tests::arrival_first_send_after_connect_is_immediate` |
| `test_simulation_250hz_gap8_sends_every_8ms_and_waits_at_most_one_input_period` | `procon-fw-core` `pace::tests::simulation_250hz_gap8_sends_every_8ms_and_waits_at_most_one_input_period` |
| `test_simulation_gap_below_the_input_period_sends_every_frame_on_arrival` | `procon-fw-core` `pace::tests::simulation_gap_below_the_input_period_sends_every_frame_on_arrival` |
| `test_simulation_quiet_pad_gets_keepalives_at_15ms` | `procon-fw-core` `pace::tests::simulation_quiet_pad_gets_keepalives_at_15ms` |
| `test_period_update_converges_and_ignores_outliers` | `procon-fw-core` `pace::tests::period_update_converges_and_ignores_outliers` |
| `test_align_waits_for_the_next_input_when_the_frame_is_half_a_period_old` | `procon-fw-core` `pace::tests::align_waits_for_the_next_input_when_the_frame_is_half_a_period_old` |
| `test_align_sends_a_fresh_frame_at_once` | `procon-fw-core` `pace::tests::align_sends_a_fresh_frame_at_once` |
| `test_align_does_not_wait_when_the_next_input_is_too_far` | `procon-fw-core` `pace::tests::align_does_not_wait_when_the_next_input_is_too_far` |
| `test_align_unknown_period_or_zero_max_defer_never_waits` | `procon-fw-core` `pace::tests::align_unknown_period_or_zero_max_defer_never_waits` |
| `test_align_overdue_input_sends_the_pending_frame` | `procon-fw-core` `pace::tests::align_overdue_input_sends_the_pending_frame` |
| `test_align_deadline_is_fixed_per_frame_and_a_new_frame_resets_it` | `procon-fw-core` `pace::tests::align_deadline_is_fixed_per_frame_and_a_new_frame_resets_it` |
| `test_align_survives_clock_wrap` | `procon-fw-core` `pace::tests::align_survives_clock_wrap` |
| `test_align_min_age_sets_the_trigger` | `procon-fw-core` `pace::tests::align_min_age_sets_the_trigger` |
| `test_simulation_without_alignment_keeps_the_phase_lock` | `procon-fw-core` `pace::tests::simulation_without_alignment_keeps_the_phase_lock` |
| `test_simulation_the_first_proposal_leaves_a_sawtooth_of_about_a_millisecond` | `procon-fw-core` `pace::tests::simulation_the_first_proposal_leaves_a_sawtooth_of_about_a_millisecond` |
| `test_simulation_alignment_keeps_the_carried_age_under_half_a_ms` | `procon-fw-core` `pace::tests::simulation_alignment_keeps_the_carried_age_under_half_a_ms` |
| `test_simulation_alignment_is_independent_of_the_starting_phase` | `procon-fw-core` `pace::tests::simulation_alignment_is_independent_of_the_starting_phase` |
| `test_simulation_alignment_without_jitter_sits_at_the_latency` | `procon-fw-core` `pace::tests::simulation_alignment_without_jitter_sits_at_the_latency` |
| `test_simulation_alignment_with_other_gaps_never_breaks_the_gap` | `procon-fw-core` `pace::tests::simulation_alignment_with_other_gaps_never_breaks_the_gap` |
| `test_simulation_alignment_quiet_pad_still_gets_the_keepalive_pace` | `procon-fw-core` `pace::tests::simulation_alignment_quiet_pad_still_gets_the_keepalive_pace` |
| `test_tick_due_and_wait` | `procon-fw-core` `pace::tests::tick_due_and_wait` |
| `test_tick_advance_keeps_the_grid_unless_late` | `procon-fw-core` `pace::tests::tick_advance_keeps_the_grid_unless_late` |
| `test_tick_survives_clock_wrap` | `procon-fw-core` `pace::tests::tick_survives_clock_wrap` |
| `test_hold_wait` | `procon-fw-core` `pace::tests::hold_wait` |
| `test_hold_wait_survives_ms_wrap` | `procon-fw-core` `pace::tests::hold_wait_survives_ms_wrap` |
| `test_max_wait` | `procon-fw-core` `pace::tests::max_wait` |
| `test_gap_doubles_after_refusal_up_to_the_ceiling` | `procon-fw-core` `pace::tests::gap_doubles_after_refusal_up_to_the_ceiling` |
| `test_gap_halves_after_good_streak_down_to_the_floor` | `procon-fw-core` `pace::tests::gap_halves_after_good_streak_down_to_the_floor` |
| `test_backoff_first_refusal_doubles_once` | `procon-fw-core` `pace::tests::backoff_first_refusal_doubles_once` |
| `test_backoff_150ms_congestion_burst_doubles_at_most_once` | `procon-fw-core` `pace::tests::backoff_150ms_congestion_burst_doubles_at_most_once` |
| `test_backoff_150ms_burst_with_the_45ms_hold_doubles_once` | `procon-fw-core` `pace::tests::backoff_150ms_burst_with_the_45ms_hold_doubles_once` |
| `test_backoff_refusal_of_a_send_made_before_the_doubling_is_ignored` | `procon-fw-core` `pace::tests::backoff_refusal_of_a_send_made_before_the_doubling_is_ignored` |
| `test_backoff_refusal_inside_the_window_is_ignored_even_for_a_later_send` | `procon-fw-core` `pace::tests::backoff_refusal_inside_the_window_is_ignored_even_for_a_later_send` |
| `test_backoff_lasting_congestion_still_backs_off_further_up_to_the_ceiling` | `procon-fw-core` `pace::tests::backoff_lasting_congestion_still_backs_off_further_up_to_the_ceiling` |
| `test_backoff_recovers_by_time_within_a_second_after_a_150ms_burst` | `procon-fw-core` `pace::tests::backoff_recovers_by_time_within_a_second_after_a_150ms_burst` |
| `test_backoff_recovery_halves_step_by_step_and_stops_at_the_floor` | `procon-fw-core` `pace::tests::backoff_recovery_halves_step_by_step_and_stops_at_the_floor` |
| `test_backoff_every_refusal_restarts_the_quiet_timer` | `procon-fw-core` `pace::tests::backoff_every_refusal_restarts_the_quiet_timer` |
| `test_backoff_follows_a_raised_floor_and_resets` | `procon-fw-core` `pace::tests::backoff_follows_a_raised_floor_and_resets` |
| `test_backoff_survives_clock_wrap` | `procon-fw-core` `pace::tests::backoff_survives_clock_wrap` |

## Beyond the Unity suites (WP5)

Tests of the modules WP5 added that have no Unity twin: `time`, `tunables`, `settings`, `identity`, `log` and `info` (in `procon-fw-core`), the extra cases of `rtcfg`, `report`, `spi_image`, `stats` and `watch`, and the replays of `tests/c_frozen.rs`, which hold what the differential properties of the removed `tests/c_parity` (10,000 cases each) compared against the C modules.

WP10 adds three to `pace::tests`: `simulation_reproduces_the_documented_numbers` (the numbers of `firmware/README.md`, which `test_pace.c` only bounds), `the_equal_clock_boundaries_are_inclusive` and `extreme_inputs_wrap_like_c_and_never_panic`; the pace kinds of the differential tests (`pace_functions_match`, `pace_backoff_walks_match`, `pace_align_walks_match`, `pace_boundary_inputs_match`) live on as the stored `tests/golden/c_parity_pace.json`.

## `unity_map_complete`

`tests/unity_map.rs` reads every case of the frozen list `tests/unity_tests.txt` (the `RUN_TEST(name)` lines of the deleted `firmware/test/**/*.c`, one `<suite file> <name>` per line) and fails when a name has no row under its suite's heading, when a row names a test that does not exist in the C suite, when a suite's row count differs from its case count, when a mapped Rust test is not a `fn` of the named module, or when a row without a Rust twin gives no reason.
