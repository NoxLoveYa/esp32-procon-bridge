/*
 * Build-time tunables. Every value can be overridden with -D in platformio.ini build_flags.
 */
#pragma once

/* ---- Serial link (PROTOCOL.md fixes baud and pins' role; pins are UART0's default pins) ---- */
#define PROCON_UART_BAUD 921600
#define PROCON_UART_TX_PIN 1
#define PROCON_UART_RX_PIN 3

/* ---- Bluetooth identity ---- */
#ifndef PROCON_DEVICE_NAME
#define PROCON_DEVICE_NAME "Pro Controller"
#endif
/* BD address OUI. 7C:BB:8A is a Nintendo OUI (the one dekuNukem's notes use). nxbt found the
 * Switch OS checks for a Nintendo address on "Pro Controller" devices (its "address masking"). */
#ifndef PROCON_OUI
#define PROCON_OUI 0x7C, 0xBB, 0x8A
#endif
/* Class of Device 0x002508: service = limited discoverable (bit 13), major = peripheral, minor = gamepad.
 * The Switch 2 only pages a device whose CoD is exactly this. The bit is set in the CoD only: the device
 * is in GENERAL discoverable mode (the controller holds one inquiry access code, see bt_hid.c). */
#define PROCON_COD_SERVICE 0x001
#define PROCON_COD_MAJOR 0x05
#define PROCON_COD_MINOR 0x02
#define PROCON_COD_VALUE (((uint32_t)PROCON_COD_SERVICE << 13) | ((uint32_t)PROCON_COD_MAJOR << 8) | \
                          ((uint32_t)PROCON_COD_MINOR << 2))
/* Device ID record: Nintendo Co., Ltd. (0x057E), Pro Controller (0x2009). */
#define PROCON_USB_VID 0x057E
#define PROCON_USB_PID 0x2009

/* ---- Report content ---- */
/* Report byte 2: battery nibble (9 = full, charging bit) | connection nibble (0 = Pro Controller). */
#ifndef PROCON_BATTERY_BYTE
#define PROCON_BATTERY_BYTE 0x90
#endif
#define PROCON_VIBRATOR_BYTE 0xB0
/* 1 = serve a made-up serial number from SPI, 0 = "no serial" (0xFF), which nxbt, HOJA and
 * pokeldn serve and which is known to pass on a Switch. */
#ifndef PROCON_SPI_SERIAL
#define PROCON_SPI_SERIAL 1
#endif
/* RGB served from SPI (nxbt notes: this set gives the usual black Pro Controller icon). */
#define PROCON_BODY_RGB 0x32, 0x32, 0x32
#define PROCON_BUTTONS_RGB 0xFF, 0xFF, 0xFF
#define PROCON_GRIP_RGB 0xFF, 0xFF, 0xFF
/* Factory stick calibration: center and +/- delta in 12-bit counts. */
#define PROCON_STICK_CENTER 0x800
#define PROCON_STICK_DELTA 0x700

/* ---- Runtime-configurable settings: defaults (PROTOCOL.md 0x13 CONFIG) ---- */
/* Each can be changed at run time over the serial link and is then kept in NVS; "reset" (key
 * 0xFF) returns to these values. Ranges are fixed by PROTOCOL.md (see rt_config.h). */
/* Key 0x01: minimum gap between 0x30 reports, ms. A real Pro Controller sends about every 15 ms,
 * HOJA's ESP32 baseband every 8 ms. pokeldn saw Bluedroid congest at 15 ms on a Switch Lite: if
 * the link drops or sends get refused, raise it (10, 12, 15). On a Switch 2 with the link kept active
 * (key 0x04 = 0) and INPUT frames every 4 ms: gap 6 sends every second frame, 125 reports a second, none
 * refused, the report follows its frame by 0.2 ms; gap 8 sends 114 a second (the arrival alignment
 * waits a frame now and then); gap 4 sends about 190 but gets about 0.5 refusals a second, each one a
 * 45 ms pause. */
#ifndef PROCON_CFG_MIN_GAP_MS
#define PROCON_CFG_MIN_GAP_MS 6
#endif
/* Key 0x02: 0 = fixed cadence of the min gap, 1 = send on INPUT arrival, rate-limited by the gap. */
#ifndef PROCON_CFG_SEND_MODE
#define PROCON_CFG_SEND_MODE 1
#endif
/* Key 0x03: gyro scaling. 0 = none, 1 = scale by elapsed/15 only above 15 ms, 2 = always.
 * Every report holds 15 ms of IMU samples and the Switch integrates 15 ms of motion per report,
 * so at an 8 ms gap the rotation would be counted almost twice without scaling. */
#ifndef PROCON_CFG_GYRO_MODE
#define PROCON_CFG_GYRO_MODE 2
#endif
/* Key 0x04: 1 = keep the sniff mode the Switch asks for, 0 = leave it once the handshake is done and
 * refuse it from then on (the link stays active). A Switch 2 whose sniff request is refused while the
 * link comes up drops the link, so sniff is always allowed at link set-up and refused on the live link
 * afterwards. In sniff at 15 ms the link carries about 65 reports a second with 2 refused a second; active
 * it carries 125 or more with none refused (measured on a Switch 2). */
#ifndef PROCON_CFG_ALLOW_SNIFF
#define PROCON_CFG_ALLOW_SNIFF 0
#endif

/* ---- Streaming cadence ---- */
/* The Switch assumes every 0x30 report carries this much motion. pro_build_full scales the gyro by
 * elapsed / this (see the gyro scaling mode). */
#define PROCON_IMU_REPORT_MS 15
/* Upper bound of the real time since the last sent report that the gyro scaling covers. */
#define PROCON_IMU_ELAPSED_MAX_MS 100
/* Order of the 3 IMU samples inside a 0x30 report. INPUT frames are oldest first. 1 = newest
 * first (SDL's Switch driver treats the last sample in the report as the oldest), 0 = as sent. */
#ifndef PROCON_IMU_NEWEST_FIRST
#define PROCON_IMU_NEWEST_FIRST 1
#endif
/* Interval while the handshake is running (nxbt: the Switch wants about 15 Hz during pairing). */
#define PROCON_HANDSHAKE_INTERVAL_MS 66
/* Quiet time after the link opens before the first report. */
#define PROCON_FIRST_REPORT_DELAY_MS 100
/* Pause after a refused send, and after the first sniff entry of a connection while the handshake
 * still runs (pokeldn's measured values). The firmware logs how long it really held the reports back
 * after a sniff change. */
#ifndef PROCON_SEND_BACKOFF_MS
#define PROCON_SEND_BACKOFF_MS 45
#endif
#ifndef PROCON_SNIFF_PAUSE_MS
#define PROCON_SNIFF_PAUSE_MS 250
#endif
/* Send mode 1: with no new INPUT frame, a keep-alive of the old state goes out this long (or one min
 * gap, if longer) after the last report: the pace of a real Pro Controller. */
#define PROCON_KEEPALIVE_MS 15
/* Gap ceiling of the send back-off (the gap doubles after a refused send, up to this). */
#define PROCON_GAP_MAX_MS 100
/* The stack refuses every send while the channel is congested, so one congestion spell gives a
 * burst of refusals. The gap doubles at most once per this window: a refusal of a send made before
 * the last doubling, or within this time of it, does not double it again. */
#ifndef PROCON_GAP_BACKOFF_WINDOW_MS
#define PROCON_GAP_BACKOFF_WINDOW_MS 200
#endif
/* A backed-off gap halves toward the configured gap after this long without a refusal (and again
 * after each further such spell), so a spell of congestion costs well under a second. */
#ifndef PROCON_GAP_RECOVER_MS
#define PROCON_GAP_RECOVER_MS 400
#endif

/* Arrival alignment (send mode 1). With the gap longer than the INPUT period, the age of the frame
 * a report carries is locked to whatever phase the first send hit (up to one input period). 1 = when
 * the gap has ended and the pending frame is at least PROCON_ALIGN_MIN_AGE_US old, wait (at most
 * PROCON_ALIGN_MAX_DEFER_US) for the next INPUT and send that, so the carried frame is nearly new.
 * Never makes the cadence faster than the gap. 0 = send as soon as the gap ends.
 *
 * The send after an aligned one is gap-driven and each cycle adds the timer / wake / build latency
 * (50..150 us) to the phase, so the age creeps up by that much per report; the trigger age sets
 * where it is pulled back. An age of 0 means "half the input period" and a max defer of 2000 is the
 * first proposal for this feature: the age then saws between 0 and 2 ms (average about 1 ms, see
 * test_pace.c). 600 us / 3500 us keeps the average under 0.5 ms at 250 Hz with a gap of 8 ms; the
 * cost is one extra wait of up to one input period every five or six reports. The max defer must be
 * at least (input period - trigger age), or the alignment never triggers. */
#ifndef PROCON_ALIGN_TO_ARRIVAL
#define PROCON_ALIGN_TO_ARRIVAL 1
#endif
#ifndef PROCON_ALIGN_MIN_AGE_US
#define PROCON_ALIGN_MIN_AGE_US 600
#endif
#ifndef PROCON_ALIGN_MAX_DEFER_US
#define PROCON_ALIGN_MAX_DEFER_US 3500
#endif
/* Margin added to the expected arrival of the next INPUT (timer, wake-up and parse latency). */
#define PROCON_ALIGN_SETTLE_US 300
/* Handshake counts as complete this long after input mode 0x30 was set, even if the Switch never
 * sends a non-zero player light. */
#define PROCON_HANDSHAKE_MAX_MS 2000

/* Stuck-link watchdog (link_watch.h): time without one accepted 0x30 report while the link is up
 * before the power-manager repair, the ACL disconnect, and the firmware restart. Longer than the
 * deliberate pauses (first report 100 ms, sniff pause 250 ms, back-off 45 ms). */
#ifndef PROCON_WATCH_REPAIR_MS
#define PROCON_WATCH_REPAIR_MS 1500
#endif
#ifndef PROCON_WATCH_DISCONNECT_MS
#define PROCON_WATCH_DISCONNECT_MS 2500
#endif
#ifndef PROCON_WATCH_RESTART_MS
#define PROCON_WATCH_RESTART_MS 4500
#endif

/* ---- Tasks (FreeRTOS priorities, core 0 = protocol CPU) ---- */
/* Core 0 runs the Bluetooth controller (CONFIG_BTDM_CTRL_PINNED_TO_CORE=0), the Bluedroid host
 * tasks (BTC 18, BTU 19; CONFIG_BT_BLUEDROID_PINNED_TO_CORE=0) and the esp_timer task. All
 * of this firmware's own tasks run on core 1 so that radio work never delays the UART or the
 * send path, and the UART interrupt is installed from a core-1 task so it also lands on core 1.
 * The send task is above the UART task: when an INPUT frame arrives, the UART task notifies it
 * and it runs at once, on the same core. */
#define PROCON_TASK_CORE 1
#define PROCON_SEND_TASK_PRIO 8
#define PROCON_RX_TASK_PRIO 6

/* ---- UART receive latency ---- */
/* RX FIFO full threshold (bytes) and RX idle timeout (symbols, one symbol = 10 bits = 10.9 us at
 * 921600): an INPUT frame (50 bytes, 0.54 ms on the wire) reaches the RX task a couple of symbols
 * after its last byte instead of waiting for the driver's defaults (120 bytes / 10 symbols). */
#define PROCON_UART_RX_FULL_THRESH 16
#define PROCON_UART_RX_TIMEOUT_SYMBOLS 2

/* ---- Bluetooth link ---- */
/* BR/EDR TX power range (esp_power_level_t, ESP_PWR_LVL_P9 = +9 dBm; the default max is +3 dBm). */
#ifndef PROCON_BT_TX_POWER_MIN
#define PROCON_BT_TX_POWER_MIN ESP_PWR_LVL_N0
#endif
#ifndef PROCON_BT_TX_POWER_MAX
#define PROCON_BT_TX_POWER_MAX ESP_PWR_LVL_P9
#endif
/* Link policy written when sniff is refused (HCI_ENABLE_MASTER_SLAVE_SWITCH only; Bluedroid's
 * default is switch|hold|sniff|park = 0x000F, also restored when sniff is allowed). */
#define PROCON_LINK_POLICY_NO_SNIFF 0x0001
#define PROCON_LINK_POLICY_DEFAULT 0x000F
