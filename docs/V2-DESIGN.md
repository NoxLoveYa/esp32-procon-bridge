# V2 design: Rust firmware, board framework, touchpad joystick mode, removal of `pc/`

Technical design and work-package plan for four changes to esp32-procon-bridge:

- **A.** Rewrite the ESP32 firmware from C to Rust on ESP-IDF.
- **B.** Add a board framework. The app detects the board and flashes the right image. Contributors can add boards.
- **C.** Add a touchpad "joystick mode" to the app.
- **D.** Delete the Python bridge (`pc/`).

Written 2026-12-01 against `main` at `8950b84`. No code is changed by this document. Back to the
[project README](../README.md); related: [ARCHITECTURE.md](ARCHITECTURE.md), [PROTOCOL.md](PROTOCOL.md),
[APP-DESIGN.md](APP-DESIGN.md), [firmware/README.md](../firmware/README.md).

Status words used below: **measured** (seen on hardware or in a run), **checked** (read in a source or a registry on
2026-12-01), **decided** (a design choice in this document), **to verify** (a work package must confirm it).

---

## 0. Recommendation

Build the Rust firmware as an ESP-IDF `std` application:

- All project logic lives in a `no_std`, allocation-free crate. It is shared with the app workspace and host-tested.
- Espressif's C Bluedroid stays. The present `bt_btc.c` stays too, as a small C component behind a narrow C API.
- The C firmware ships until the Rust firmware passes a hardware parity checklist in one session at the end. Then the C firmware is deleted.

Add a protocol revision 2 with one new command, `COMMAND 0x03`, and one new frame, `INFO` (0x25). The app learns
the board, version and firmware implementation from INFO. It falls back to espflash chip detection when no
firmware answers. Delete `pc/` first, which removes Python from every protocol change. The goldens become frozen,
hash-checked fixtures.

### 0.1 Key decisions

| # | Decision | Reason (one line) |
|---|---|---|
| D1 | Firmware = Rust `std` app on ESP-IDF v5.5.3 via `esp-idf-sys 0.39.0` / `esp-idf-hal 0.48.0` / `esp-idf-svc 0.54.2` | The user's choice. The same IDF patch release as the shipped C build (framework-espidf 3.50503.0), so Bluedroid behaves the same and NVS/bond formats match |
| D2 | Bluedroid (C) stays; no Rust Bluetooth stack | No Rust stack implements BR/EDR HID device (sources in 3.1) |
| D3 | `bt_btc.c` stays as the C component `procon_bt_shim`, unchanged in logic | It reads private Bluedroid structs. Compiled C against the exact IDF headers always gets the field offsets right. bindgen of private headers or hand-written offsets in Rust would be fragile and dangerous |
| D4 | The debug-log `vprintf` hook also moves into the C shim | Stable Rust cannot take a `va_list`. The hook stays 30 lines of C and pushes into a FreeRTOS ring buffer that Rust drains |
| D5 | New crate `app/crates/procon-fw-core` (`#![no_std]`, `#![forbid(unsafe_code)]`, no allocation) holds every firmware rule | Host tests on stable Rust in the existing `app-rust` CI job; reusable by a future Pico W port; keeps `unsafe` in two FFI files |
| D6 | `procon-protocol` becomes `no_std` with a default `std` feature and gains the firmware-side parser, STATS packing and INFO | One crate encodes and decodes both directions, so cross-direction property tests replace the Python oracle |
| D7 | The Rust firmware lives in `firmware-rs/` during migration and moves to `firmware/` when the C firmware is deleted | The C firmware stays buildable and shipped until parity, with no path tricks |
| D8 | Port first, then improve: same tasks, cores, priorities, timers and flags as the C firmware | The tuning was won on a real Switch 2. Structural changes are follow-ups after parity |
| D9 | 137 Unity tests ported 1:1, plus differential tests that run the C modules (compiled with `cc`) against Rust, plus frozen C-output fixtures that outlive the C code | Strongest host-side parity proof. It survives the deletion of the C firmware |
| D10 | Protocol revision 2: `COMMAND 0x03` (request INFO) and `INFO 0x25` (board id, version, implementation, capabilities, chip, BD address). Sent at boot and on request. The C firmware implements it too | Fixes "version unknown after flashing" for the shipped firmware. Old apps ignore unknown frame types; old firmware logs `command: unknown 0x03` and the app treats it as protocol 1 |
| D11 | Boards are data: `boards/<id>/board.toml` + `partitions.csv`, validated by the crate `procon-boards` in CI. First board: `esp32-devkit` | A new board on a supported chip family is a TOML file and a CI run, with no app code |
| D12 | Release bundle = per-board folders + `manifest.json` schema 2. The app embeds them via a manifest-driven `build.rs`. `stage-firmware.ps1` is replaced by a Rust `stage` example | One parser for the manifest, in the crate that flashes it. Cross-platform. No duplication between the script and the crate |
| D13 | App board detection order: user override, then firmware INFO, then espflash `device_info()`, then the single matching board | VID:PID of CP210x/CH340 says nothing about the chip. INFO is free when firmware runs. The chip probe resets the board, so it runs only when needed |
| D14 | Touchpad joystick mode in `bridge-core::touch`: relative velocity, then deadzone, then curve, then max deflection, combined with the physical stick by `add` (default) or `max`. Allocation-free and driven by the pad's own sensor clock | Deterministic and unit-testable with a virtual clock. The default mode stays byte-identical, so the frozen goldens still prove the old path |
| D15 | Touch offsets per device. The DualSense standard is common block +32. SCUF needs a quirk table (`1B1C:3A27` puts the touch block at +31; `3A29` to be verified on hardware) | A third-party reverse engineering of a SCUF in PS mode found the touch block one byte early (5.1/6.1) |
| D16 | `tools/procon_input.py` becomes the Rust example `bridge-core/examples/procon_input.rs`. `tools/bt_inquiry.py` stays a standalone stdlib script | `procon_input.py` imports the deleted `pc/protocol.py` and duplicates `procon-protocol`. `bt_inquiry.py` has no `pc/` dependency, and a port would add Win32 Bluetooth bindings for no gain |
| D17 | The goldens become frozen fixtures with SHA-256 checked by a Rust test, and `*.json` is pinned to LF in `.gitattributes` | Keeps their value as an oracle from a second implementation and blocks silent edits |
| D18 | All hardware work runs in one session at the end (WP15, WP16) | The user's COM3 is busy now |

---

## 1. Requirements and constraints

### 1.1 From the brief (not reopened)

- R1. The firmware is Rust on ESP-IDF (esp-idf-svc/hal/sys). All project logic is safe Rust. Bluedroid stays, behind
  thin FFI. The private-Bluedroid hacks may stay as a minimal C shim if that is safest (decided: yes, D3).
- R2. Hardware: classic ESP32 only for now (Elegoo ESP32-WROOM-32 with CP210x). The same `docs/PROTOCOL.md`. Speed is
  equal or better.
- R3. The 137 Unity tests are ported to host-runnable Rust tests.
- R4. The C firmware stays shipped until the Rust firmware passes a hardware parity checklist. Then it is removed.
- R5. A board framework (format, CI build per board, release bundle and manifest, firmware-reported board id, app
  detection with espflash, image choice, override, messages for unsupported chips, flashing with the right offsets,
  contributor guide with template, CI validation, firmware HAL/trait boundaries).
- R6. Touchpad modes `default` and `joystick`. Joystick mode drives a chosen stick with relative velocity mapping.
  It has curves (linear, power, S-curve, custom points with an editor), sensitivity, deadzone, max deflection,
  smoothing, decay or return-to-center, combination with the physical stick, and defaults. The click keeps
  Capture by default. Firmware and protocol stay unchanged.
- R7. Delete `pc/`: freeze the goldens, remove the CI jobs and ruff targets, fix the docs, and decide about the tools.
- R8. Hardware packages run together at the end. Do not commit.

### 1.2 Found in the repo

- C1. **Protocol rule** (CONTRIBUTING.md): a change to PROTOCOL.md updates every implementation in the same PR. After
  WP1 that means the C firmware (until WP14), the Rust firmware and the app.
- C2. **The app parses some LOG text.** `rx.rs` takes the version from a LOG line that starts with `procon-bridge `.
  The supervisor parses `cfg 0xKK=V` and `cfg 0xKK rejected` replies (`parse_cfg_reply`). The Rust firmware must
  emit these strings byte for byte.
- C3. **Flash layout** is fixed in `firmware-flash/src/layout.rs` and tested against `firmware/partitions.csv`:
  bootloader at 0x1000, table at 0x8000, `nvs` 0x9000 (size 0x6000), `phy_init` 0xF000, `factory` 0x10000
  (size 0x180000). A normal flash never writes `nvs`.
- C4. **NVS contents that must survive** the C-to-Rust switch: namespace `procon`, keys `bdaddr` (6-byte blob),
  `host` (6-byte blob), `c_gap`, `c_mode`, `c_gyro`, `c_sniff` (u16). Bluedroid's own bond storage is in the same
  partition, managed by IDF.
- C5. **App hot path rules** (APP-DESIGN 4.3): no allocation, locks, logging or sleeps in `bridge-input` and
  `bridge-rx`. `tests/no_alloc.rs` enforces this in release builds.
- C6. **The app MSRV** is 1.95 (espflash 4.7.0). `src-tauri` builds only on Windows. The three pure crates build on
  Linux too.
- C7. **The firmware is built by PlatformIO** `espressif32@6.13.0` (IDF 5.5.3) in CI jobs `firmware-tests` and
  `firmware-build`. The app embeds the images staged by `scripts/stage-firmware.ps1`.
- C8. **The C firmware IDF optimisation** is the IDF default (`CONFIG_COMPILER_OPTIMIZATION_DEBUG`, `-Og`). It is not
  overridden in `sdkconfig.defaults`. The Rust build matches it with `[profile.release.package.esp-idf-sys]
  opt-level = 1` (esp-idf-sys maps the cargo opt-level of its own package to the IDF setting: `s` is `-Os`, `1` is
  `-Og`); `scripts/check_sdkconfig.py --generated` compares the two generated sdkconfig files.
- C9. `*.json` has no LF rule in `.gitattributes`. A hash check of the goldens needs one (D17).
- C10. **The current firmware version string** is `FW_VERSION "0.2.0"` in `main.c`. The app reads it from the boot LOG
  only, so after a flash the app shows "unknown until the ESP32 restarts" (`FirmwarePanel.tsx`) when it misses that
  line.
- C11. The ESP32 target `xtensa-esp32-espidf` has 32-bit atomics only. `procon-fw-core` uses no `AtomicU64` (times
  are wrapping `u32`, as in C).

---

## 2. Firmware behaviour inventory (parity list)

Every behaviour below must exist in the Rust firmware. "Rust home": `core::<mod>` = `procon-fw-core`,
`proto::<mod>` = `procon-protocol`, `fw::<mod>` = `firmware-rs/src`, `shim` = the C component. "Check": `U` = ported
Unity test, `D` = differential C/Rust test, `S` = host simulation scenario (WP12), `H##` = hardware checklist item
(3.12.4). LOG texts in backticks are exact and must not change.

### 2.1 Boot, platform, build settings

| ID | Behaviour | C source | Rust home | Check |
|---|---|---|---|---|
| F01 | `nvs_flash_init`; on `NO_FREE_PAGES` or `NEW_VERSION_FOUND`, erase and init again | `main.c` | `fw::main` (`EspDefaultNvsPartition::take` does the same; to verify) | H02 |
| F02 | Settings load from NVS before the link starts (the first INPUT may arrive at once) | `main.c` | `fw::main` | H15 |
| F03 | The link (UART) starts before Bluetooth, so later failures reach the PC | `main.c` | `fw::main` | H01 |
| F04 | Neutral RUMBLE `00 01 40 40 00 01 40 40` at boot | `main.c` | `fw::main` | H01 |
| F05 | `procon-bridge <ver> boot, reset reason <n>` then `settings: gap=<g> mode=<m> gyro=<y> sniff=<s>` | `main.c` | `fw::main` + `core::log` | H01, S01 |
| F06 | `nvs init failed 0x..` / `bluetooth start failed 0x..`; after a failed start, the main loop pushes STATUS idle every 1 s | `main.c` | `fw::main` | review |
| F07 | sdkconfig: `CONSOLE_NONE`, bootloader and log level NONE, panic print and reboot, `FREERTOS_HZ=1000`, BR/EDR only, HID device, `MODEM_SLEEP=n`, `BT_STACK_NO_LOG`, BTC stack, and the bonding-removal option | `sdkconfig.defaults` | `firmware-rs/sdkconfig.defaults` (copy + Rust additions, 3.5.5) | WP9 diff check |
| F08 | Build-time tunables overridable (`-DPROCON_CFG_MIN_GAP_MS=30` and the rest of `config.h`) | `config.h` | `core::tunables` + `firmware-rs/build.rs` env overrides `PROCON_*` | WP9 test |

### 2.2 Serial link

| ID | Behaviour | C source | Rust home | Check |
|---|---|---|---|---|
| F09 | UART0 921600 8N1 on GPIO1/GPIO3; RX ring 2048, TX ring 1024; RX FIFO full threshold 16; RX timeout 2 symbols; input flushed at init | `link.c`, `config.h` | `fw::platform::uart_link` (esp-idf-hal `UartDriver` + raw `uart_set_rx_full_threshold` / `uart_set_rx_timeout`) | H19 |
| F10 | The UART driver is installed from the RX task on core 1, so its ISR runs on core 1. Boot waits for it (2 s timeout) | `link.c` | `fw::platform::uart_link` | H19, review |
| F11 | RX loop: block for 1 byte (10 ms), then read what is buffered (≤127) without waiting; feed the parser; after the read, notify the send task once if an INPUT was stored; tick the stall timer | `link.c` | `fw::link` | H06 |
| F12 | Firmware-side parser: accepts only INPUT/45, COMMAND/1, PING/4, CONFIG/3. A bad header, CRC or sync drops one byte and replays. A partial frame stalled 50 ms is dropped. Counters good/garbage/bad_header/bad_crc/stalled | `frame_parser.c` | `proto::esp_parser` | U (18), D |
| F13 | Every 5 s, only when non-zero: `link: dropped %u bad-crc %u bad-header %u stalled in 5s` | `link.c` | `fw::link` | H19 |
| F14 | TX: one mutex, encode into a static buffer, `uart_write_bytes` | `link.c` | `fw::link` | review |
| F15 | PONG from the RX task as soon as PING is parsed. The clock is read with the TX lock held. It goes out before the INPUT wake-up of the same read | `link.c` | `fw::link` | H16 |
| F16 | LOG is truncated at 120 bytes. The debug build prefixes `I (<ms>) app: ` | `link.c` | `core::log::LineBuf<120>` | U (new), H20 |
| F17 | STATUS on every change, on COMMAND 0x02, and every 1 s. Byte 1 = the last player-light byte | `bt_hid.c` | `core::bridge` + `fw::status` | S02, H01 |
| F18 | STATS every 1 s in states 3/4: 13 saturating u16, averages rounded down, counters reset each second | `bridge_stats.c`, `bt_hid.c` | `core::stats` + `proto::Stats::to_bytes` | U (13), D |

### 2.3 Input and reports

| ID | Behaviour | C source | Rust home | Check |
|---|---|---|---|---|
| F19 | INPUT stored with an `esp_timer` time stamp in a critical section; EWMA (1/8) of the period, ignoring <0.5 ms and >20 ms; unsent flag; input counter | `bt_hid.c`, `pace.c` | `core::bridge::InputSlot`, `core::pace::period_update` | U, S03 |
| F20 | Wake on button while asleep: any bit except shared-byte 0x40/0x80 | `bt_hid.c` | `core::bridge` | S08, H11 |
| F21 | No valid INPUT for 100 ms → neutral (no buttons, sticks `00 08 80`, IMU accel −688,0,4038 and gyro 0 in all 3 samples). LOG `input: active` / `input: none for 100 ms, neutral` on change | `bt_hid.c`, `pro_report.c` | `core::report`, `core::bridge` | U, S03 |
| F22 | The wait statistic counts only the first report that carries a frame. The unsent flag is restored when the call fails or when closing | `bt_hid.c` | `core::bridge` | S04 |
| F23 | 0x30 body: timer (`esp_timer/5000`), battery 0x90, buttons, sticks, vibrator 0xB0, IMU. IMU zeroed until subcommand 0x40 enables it | `pro_report.c` | `core::report` | U, D |
| F24 | IMU samples reordered newest first (`PROCON_IMU_NEWEST_FIRST=1`) | `pro_report.c` | `core::report` | U, D |
| F25 | Gyro scaling 0/1/2: × elapsed/15000 µs, rounded half away from zero, saturated; accel untouched; elapsed capped at 100 ms; nominal when nothing was sent yet | `pro_report.c` | `core::report` | U, D |
| F26 | Subcommand replies: every listed subcommand with its ack and data (0x01 pairing, 0x02 device info fw 3.72 type 3, 0x10 SPI read capped, 0x11/0x12 write protected, 0x21 MCU "not initialised" with byte 47 = 0xC8, 0x50 voltage 0x0640, 0x52 GPIO 0x14). Anything else gets `80 <sub> 03` | `pro_report.c` | `core::report` | U, D |
| F27 | Rumble bytes 1..8 of 0x01/0x10 forwarded only on change; cache cleared per session and with every neutral RUMBLE | `pro_report.c`, `bt_hid.c` | `core::report`, `core::bridge` | U, S05, H13 |
| F28 | Player-light change pushes STATUS. Streaming is ready when lights are non-zero, or 2000 ms after mode 0x30 | `pro_report.c` | `core::report` | U, S02 |
| F29 | Subcommand 0x06 arg 0 = disconnect request (sleep) | `pro_report.c` | `core::report` | U, S08 |
| F30 | SPI image: serial `XAW1` + 8 digits from the BD address hash; device type 3 / 0xA0; colours valid; IMU calibration (origins 0, 0x4000, 0x343B); stick calibration centre 0x800 ± 0x700; colours `#323232/#FFFFFF`; horizontal offsets `50 FD 00 00 C6 0F`; stick parameters twice; user calibration 0xFF | `spi_image.c` | `core::spi_image` | U, D |
| F31 | The 170-byte HID descriptor (exact bytes). SDP strings in 50-byte buffers ("Wireless Gamepad", "Gamepad", "Nintendo": Bluedroid copies 50 bytes whatever the length). Subclass 0x08, zero QoS | `bt_hid.c` | `core::identity` (bytes) + `fw::bt::hidd` (static `[u8; 50]`) | U (new), H04 |
| F32 | GET_REPORT 0x30 answered with a full report (nominal elapsed). Others get `ERR_INVALID_REP_ID`. SET_REPORT output is handled, then answered with HANDSHAKE success | `bt_hid.c` | `fw::bt::hidd` → `core::bridge` | S02 |

### 2.4 Pacing

| ID | Behaviour | C source | Rust home | Check |
|---|---|---|---|---|
| F33 | Handshake on a 66 ms fixed tick. The first report comes 100 ms after OPEN | `bt_hid.c`, `config.h` | `core::bridge::SendPacer` | S02 |
| F34 | Mode 1: on arrival, limited by the gap, keep-alive `max(gap, 15 ms)`. Mode 0: fixed tick of the gap. A late tick never brings the next one sooner | `pace.c` | `core::pace` | U, D, S03 |
| F35 | Arrival alignment: min age 600 µs, max defer 3500 µs, settle 300 µs; one deadline per frame | `pace.c` | `core::pace::Align` | U (47 incl. sim), D |
| F36 | Wait = `esp_timer` one-shot, plus a bounded notification wait of `max(gap, wait) + 20 ms` | `bt_hid.c` | `fw::send` (`EspTimer::after`, task notification) | H06 |
| F37 | Stamp "last sent" before the call and roll it back on failure. A failed call holds 45 ms and restores unsent | `bt_hid.c` | `core::bridge::SendPacer` | S04 |
| F38 | A refused send holds 45 ms. "Last sent" rolls back only if it is still this call (prev rules). The gap doubles at most once per 200 ms window, up to 100 ms, and halves after 400 ms quiet. LOG `send refused (status S reason R), gap now N ms` / `no refusal for 400 ms, gap back to N ms` | `bt_hid.c`, `pace.c` | `core::pace::Backoff`, `core::bridge` | U, D, S04, H07 |
| F39 | A refused 0x21 reply holds too. Only 0x30 drives back-off. The kind comes from the event's report id. Events with report_type 0 still advance the call queue | `bt_hid.c` | `core::bridge` | S04 |
| F40 | Call/event pairing queue: capacity 16, drop the oldest, unpush on call failure, reset per connection | `bridge_stats.c` | `core::stats::TxQueue` | U, D |
| F41 | CONFIG of the gap (or reset) ends the back-off. Any CONFIG wakes the send task | `bt_hid.c` | `core::bridge` | S06 |
| F42 | Sniff pause: the first sniff entry before streaming holds 250 ms. LOG `sniff pause over: reports held N ms (configured 250 ms)` | `bt_hid.c` | `core::bridge` | S07 |
| F43 | Closing flag (sleep, disconnect, forget, VC unplug, CLOSE): no 0x30 from then on, cleared at the next connection | `bt_hid.c` | `core::bridge` | S08 |
| F44 | Streaming start: state 4, strikes = 0, sniff enforce timer armed, policy change posted to BTC, LOG `handshake done, streaming 0x30: min gap %u ms, mode %u` | `bt_hid.c` | `core::bridge` | S02 |

### 2.5 Bluetooth bring-up, identity, discoverability

| ID | Behaviour | C source | Rust home | Check |
|---|---|---|---|---|
| F45 | BD address from NVS `bdaddr` (valid when not multicast), else OUI `7C:BB:8A` + 3 random bytes, saved. Base MAC = address − 2 in the last byte, set before controller init. LOG `bd addr XX:..[ (differs from wanted)]` | `bt_hid.c` | `core::identity::bd_addr_policy` + `fw::bt::start` | U (new), H02 |
| F46 | Release BLE memory; controller init + enable classic; `esp_bt_sleep_disable`; TX power N0..P9 before `esp_bluedroid_init`. LOG `bt: sleep_disable 0x.., tx power set 0x.. (levels a..b, +9 dBm is 7)` | `bt_hid.c` | `fw::bt::start` (raw esp-idf-sys, same order) | H01 |
| F47 | Bluedroid init and enable, then install the auth-complete hook. LOG `auth-complete hook installed` / `NOT installed (BTM callback missing)` | `bt_hid.c`, `bt_btc.c` | `fw::bt::start` + `shim` | H01, H05 |
| F48 | GAP callback, name `Pro Controller`, SSP IO capability NONE, CFM auto-accept, legacy PIN `0000` | `bt_hid.c` | `fw::bt::gap` | H04 |
| F49 | HID INIT → register app → CoD (service 0x001, major 5, minor 2) set before scan → SDP init + DI record (057E/2009, v0x0001, primary, USB source, profile 0x0103) → default link policy 0x000F (LOG `link policy 0x000F: sniff allowed while the link comes up`) → tasks started once → reconnect to stored host after 300 ms (LOG `reconnect to stored host ...`) or pairing | `bt_hid.c` | `fw::bt::{hidd,sdp}` → `core::bridge` | H04 |
| F50 | Host written to NVS `host` on the first connection to a new host, by the manager task | `bt_hid.c` | `core::bridge` + `fw::mgr` | H02 |
| F51 | General discoverable (not limited). CoD bit 0x2000 enforced every 200 ms: compare the BTM CoD, rewrite it, LOG `cod 0x.. -> 0x002508 (rc 0x..)` the first time and on failure; 150 ms later cycle HCI Write Scan Enable 0 → previous value (relatch) | `bt_hid.c` | `core::bridge::CodEnforcer` + `shim` | S09, H03 |
| F52 | 500 ms after entering pairing: `class of device 0x...... (want 0x002508)`, `bd addr ...`, `btm: disc .. inq ../.. conn .. page ../.. cod 0x......`, HCI probes 0x0C19/0x0C38/0x0C39/0x0C23 40 ms apart with `hci 0xOPCODE status 0x..: params` | `bt_hid.c` | `fw::mgr` + `shim` | H03 |
| F53 | Scan modes per state: pairing = connectable + general discoverable; connecting/asleep = connectable + not discoverable; connected = neither | `bt_hid.c` | `core::bridge` (action) | S01, S08 |

### 2.6 Hard-won Bluedroid fixes

| ID | Behaviour | C source | Rust home | Check |
|---|---|---|---|---|
| F54 | **Re-auth race:** BTM auth-complete wrapper sets `BTM_ACL_LEGACY_AUTH_SELF` on success, in the BTU task, right after the stack resets it | `bt_btc.c` | `shim` (unchanged C) | H04, H05 |
| F55 | **Re-auth race, stored host:** `ACL_CONN_CMPL` success from the stored host marks the link authenticated. A stranger keeps the full check | `bt_hid.c` | `fw::bt::gap` → `shim` | H05 |
| F56 | Three failed authentications in a row against the stored host while not connected → forget. LOG `auth ok`, `auth failed, status %d`, `stored Switch keeps refusing our key, forgetting it` | `bt_hid.c` | `core::bridge` | S10 |
| F57 | **HID congested flag:** reset the HID flags when a link closes (only if `conn_state` is UNUSED) and before every connect (queued in BTC ahead of the connect call) | `bt_btc.c`, `bt_hid.c` | `shim` + `core::bridge` (order) | S11, H10 |
| F58 | Clear a stale congested flag at OPEN. LOG `hid: stale congested flag cleared at connect` | `bt_hid.c` | `fw::bt::hidd` + `shim` | H10 |
| F59 | Record refusal detail (status, reason, type) for LOG lines | `bt_hid.c` | `core::bridge` | S04 |
| F60 | **Sniff at set-up:** the default policy always allows sniff (0x000F) | `bt_hid.c` | `core::bridge` + `shim` | H04 |
| F61 | **Sniff after streaming:** with sniff=0, `bta_sys_clear_policy(HD, sniff\|park\|hold, peer)` from BTC; with sniff=1, `bta_sys_set_policy`. LOG `sniff cleared in the link policy on this link (key 0x04 = 0)` / `sniff allowed again on this link (key 0x04 = 1)` | `bt_hid.c`, `bt_btc.c` | `core::bridge` + `shim` | H08 |
| F62 | **pm_pend fix:** every 400 ms while streaming with sniff=0 and interval ≠ 0: clear the policy again, drop the stale `pm_pend_link_hdl`, send HCI Exit_Sniff (0x0804). LOG the first 10 tries `sniff N slots although refused: clearing the link policy again (try K)`, plus `pm: acl 0x.. state 0x.. interval N, power command pending on 0x..` and `exit sniff command not sent` | `bt_hid.c`, `bt_btc.c` | `core::bridge` + `shim` | S07, H08 |
| F63 | Mode change event: sniff interval (STATS), entry count, "forced" flag. Status task logs once a second when the count changed: `link mode: N sniff entries (+d), now sniff X slots (Y.YY ms)[...]` / `... now active[...]` | `bt_hid.c` | `core::bridge` + `fw::status` | S07, H08 |
| F64 | CONFIG 0x04/0xFF while connected → BTC message applies the default and live policy. LOG `sniff policy change not queued: applies at the next connection` on failure | `bt_hid.c` | `core::bridge` | S06 |
| F65 | **Stuck-link watchdog:** stages 1.5 / 2.5 / 4.5 s, at least 10 reports per window, polled every 200 ms by the manager task. `linked = connected && !closing && !forgetting && !asleep`. Epoch reset per connection | `link_watch.c`, `bt_hid.c` | `core::watch` + `core::bridge` | U (10), D, S12, H09 |
| F66 | Repair (BTC): `pm_repair` (stale pending → active, clear the stored bit, invalidate the pending handle, Exit_Sniff, `l2c_link_check_send_pkts`), clear congested. 3 diagnostic LOG lines `watchdog: link stuck, repair: ...`, `watchdog: hid layer: ...`, `watchdog: l2cap: ...` | `bt_hid.c`, `bt_btc.c` | `shim` + `fw::bt::quirks` | H09 |
| F67 | Disconnect stage: HCI Disconnect 0x0406 reason 0x13 via BTC (`watchdog: no report accepted for 2500 ms, dropping the link (n)`). The second strike without streaming in between restarts. The restart stage sends neutral RUMBLE, waits 100 ms, then `esp_restart` (`watchdog: link stuck again, restarting the firmware`) | `bt_hid.c` | `core::bridge` + `fw::mgr` | S12, H09 |

### 2.7 Connection management

| ID | Behaviour | C source | Rust home | Check |
|---|---|---|---|---|
| F68 | Connect: in-flight flag, start time, HID flag reset queued first, `esp_bt_hid_device_connect`. On failure, retry after 1.5 s (fails < 2), 3 s (< 5), else 5 s | `bt_hid.c` | `core::bridge::ConnManager` | S13 |
| F69 | A connect stuck 12 s counts as a failure and is retried | `bt_hid.c` | `core::bridge::ConnManager` | S13 |
| F70 | OPEN failure: BUSY counted, 5 in a row → `hid layer stuck busy, restarting` + restart. Log the first 3 and every 10th `connect failed (status %d)`. Any non-BUSY result resets the count | `bt_hid.c` | `core::bridge::ConnManager` | S13 |
| F71 | Disconnected: neutral RUMBLE if it was connected; duplicates ignored; sleep path → idle state 0 (`disconnected, Switch asleep: idle until a button is pressed`); else reconnect 1 s (was connected) or after the retry delay; pairing when no host; `disconnected`; `acl disconnected, reason 0x%02X` | `bt_hid.c` | `core::bridge` | S08, S13 |
| F72 | Wake: a button while asleep → `button pressed while idle: reconnecting`, state 2. Give-up after 30 s → idle again (`no reconnect after 30 s: idle until a button is pressed`) | `bt_hid.c` | `core::bridge::ConnManager` | S08, H11 |
| F73 | Disconnect request (sleep): closing, then `esp_bt_hid_device_disconnect`. On failure resume (clear closing and sleep-requested, wake send). LOG `Switch asked to disconnect` | `bt_hid.c` | `core::bridge` | S08 |
| F74 | Forget (COMMAND 0x01 or F56): ignored while running (`command: forget host`). Clear host + NVS (`forget: host cleared`), neutral RUMBLE, closing, VC unplug. Done → remove every bond → pairing. Failure or 3 s timeout → `forget: unplug failed, restarting` + restart | `bt_hid.c` | `core::bridge::ConnManager` | S10, H12 |
| F75 | VC unplug from the Switch: erase host, neutral RUMBLE, `Switch unplugged us; waiting for pairing`, pairing | `bt_hid.c` | `core::bridge` | S10, H12 |
| F76 | COMMAND 0x02 → STATUS. Unknown → `command: unknown 0x%02X` | `bt_hid.c` | `core::bridge` | S01 |
| F77 | Subcommand log: first 40 per connection, `sub 0x10 spi read AAAAAAAA len N` / `sub 0xNN` | `bt_hid.c` | `core::bridge` | S02 |
| F78 | `on_connected` resets session, counters, back-off, period EWMA, sniff counters, queue, stats, first-report hold, epoch, scan mode, then state 3 and `connected to XX:XX:XX:XX:XX:XX` | `bt_hid.c` | `core::bridge` | S02 |

### 2.8 Settings, debug build

| ID | Behaviour | C source | Rust home | Check |
|---|---|---|---|---|
| F79 | Settings are atomics; CONFIG checked against ranges; LOG `cfg 0x%02X=%u`, `cfg 0x%02X rejected`, `cfg 0xFF reset: gap=%u mode=%u gyro=%u sniff=%u`. NVS keys `c_gap` `c_mode` `c_gyro` `c_sniff` (u16) in `procon`. Only keys set explicitly are stored (saved mask); reset erases them; a stored value out of range falls back; persisted only from the manager task | `settings.c`, `rt_config.c` | `core::rtcfg`, `core::settings` (policy) + `fw::settings` (NVS) | U (9), D, S06, H15 |
| F80 | Debug build: `esp_log` vprintf hook, 200-character lines, 12 KB ring, drain task priority 2 core 1, `dbg: N log lines dropped (ring full)`. `BT_*` tags at DEBUG on at boot, on a link drop and on watchdog, WARN 2.4 s into streaming. `sdkconfig.debug` layered on top | `debug_log.c`, `sdkconfig.debug` | `shim` (hook) + `fw::debug_log` (drain, feature `debug-log`) | H20 |
| F81 | Debug commands 0x70..0x77 (graceful disconnect, PM stress, no-page window, fake PM pending once / persistent, set congested, toggle flag fixes, raw ACL disconnect), `PROCON_DEBUG_HOST_BYTES` | `bt_hid.c` | `core::bridge` (feature `debug-cmds`) + `fw` | H09, H20 |
| F82 | **New:** INFO frame at boot and on COMMAND 0x03 (section 4) | — | `proto::info`, `core::info` | U, S01, H01 |

---

## 3. Part A: Rust firmware

### 3.1 Why Bluedroid stays (no Rust Classic HID device stack)

Checked 2026-12-01:

- **esp-idf-svc 0.54.2** `src/bt.rs` declares only these Bluetooth modules: `a2dp`, `avrc`, `ble`, `gap` (Classic),
  `hfp`, `spp`. There is no HID device wrapper. esp-idf-sys 0.39 does generate raw bindings for `esp_hidd_api.h` and
  `esp_sdp_api.h` when `CONFIG_BT_HID_ENABLED` is set (`src/include/esp-idf/bindings.h`, lines 780-785). The
  firmware uses those raw bindings.
- **esp-radio 0.18.0** (esp-hal, `no_std`): its README lists Wi-Fi, BLE, coexistence and ESP-NOW for the ESP32, and
  recommends TrouBLE as the Bluetooth stack. There is no BR/EDR.
- **TrouBLE** (embassy-rs): BLE host only.
- **cyw43** (Pico W): its Bluetooth is an HCI transport used with TrouBLE (BLE). BR/EDR HID device on the Pico W
  exists only in C (BTstack). That is why a future Pico W port keeps a C stack too (5.8).
- **BlueR**: Linux BlueZ client, not embedded.

So the BR/EDR host stack (L2CAP, SDP, HIDD, SSP) stays Espressif's C Bluedroid, reached through esp-idf-sys.

### 3.2 Layout and crates

```
app/                                   host workspace (stable Rust >= 1.95), unchanged root
  crates/
    procon-protocol/    no_std + "std" feature (default). Frames, CRC-8, PC decoder, firmware parser
                        (esp_parser, from frame_parser.c), INFO encode/parse, STATS pack/parse, CONFIG table
    procon-fw-core/     NEW. no_std, no alloc, forbid(unsafe). Every firmware rule: tunables, time (Us32),
                        rtcfg, spi_image, report, pace, stats, watch, identity, info, settings policy, log,
                        bridge (the bt_hid.c logic as a sans-IO core), hal traits, testkit (feature)
    procon-boards/      NEW. board.toml schema, loader, validation, chip capability table, matching
    bridge-core/        app logic (+ touch.rs, + examples/procon_input.rs)
    firmware-flash/     multi-board manifest, per-board layout, chip detection, stage example
  src-tauri/, src/      app shell and UI
boards/
  esp32-devkit/board.toml, partitions.csv
firmware-rs/                           ESP-IDF firmware (own workspace, toolchain "esp"); becomes firmware/ in WP14
  Cargo.toml  Cargo.lock  rust-toolchain.toml  build.rs  .cargo/config.toml  .cargo/debug-log.toml
  sdkconfig.defaults  sdkconfig.debug
  components/procon_bt_shim/  CMakeLists.txt  bt_shim.c  debug_hook.c  include/procon_bt_shim.h
  src/
    main.rs                 boot sequence (F01-F06, F82)
    board.rs                include!(generated consts from boards/<id>/board.toml)
    platform/espidf/        clock.rs, tasks.rs (thread spawn config), timer.rs, nvs_store.rs, uart_link.rs, panic.rs
    bt/bluedroid/           ffi.rs (the only unsafe Bluetooth code), start.rs, hidd.rs, gap.rs, sdp.rs, quirks.rs
    link.rs  send.rs  mgr.rs  status.rs  settings.rs  debug_log.rs (feature)
firmware/                              C firmware (PlatformIO), shipped until WP14 deletes it
```

**Sharing `procon-protocol`** (decided): the firmware depends on it by path
(`../app/crates/procon-protocol`, `default-features = false`).

- Cargo resolves `workspace = true` fields of a path dependency from the dependency's own workspace root
  (`app/Cargo.toml`). The app's `[profile]` and `.cargo/config.toml` do not apply to the firmware build.
- In `no_std` mode the crate keeps everything except `encode_frame_vec` (behind `std`) and `serde`/`thiserror`
  derives: serde with `default-features = false, features = ["derive"]`, thiserror 2 with
  `default-features = false`.
- The `std` feature is default, so the app sees no change.
- The PC decoder (`FrameDecoder`, f64 time) stays as it is. The firmware uses the new `esp_parser::EspParser`
  (millisecond `u32` time, accepted-type table), a port of `frame_parser.c`.

**`procon-fw-core` is `no_std` without alloc** (decided): the C code allocates nothing on the paths that matter, so
this costs nothing. It makes the core usable by an embassy-based Pico W port.

Dependencies:

- `procon-protocol` (no default features)
- `critical-section 1.2` (portable critical sections; the firmware implements it itself with an IDF spinlock in
  `critical.rs`; host tests use the `std` implementation)
- `cc 1.12` as a build-dependency only under the `c-parity` feature (3.12.2)

### 3.3 The C shim component (decided)

`firmware-rs/components/procon_bt_shim/` is registered through esp-idf-sys:

```toml
# firmware-rs/Cargo.toml
[[package.metadata.esp-idf-sys.extra_components]]
component_dirs = ["components/procon_bt_shim"]
bindings_header = "components/procon_bt_shim/include/procon_bt_shim.h"
bindings_module = "shim"
```

- `bt_shim.c` = today's `bt_btc.c`, renamed with a `shim_` prefix. Its logic is unchanged. Its `CMakeLists.txt` keeps
  the private include list of today's `firmware/src/CMakeLists.txt`, for this file only.
- The public header holds plain C types only (no Bluedroid types), so bindgen output is stable.
- API (same semantics as `bt_btc.h`):
  - `shim_run(fn, arg)`
  - `shim_set_peer_sniff`, `shim_pm_state`, `shim_force_active`, `shim_pm_repair`
  - `shim_hid_clear_congested`, `shim_hid_state`, `shim_hid_reset_flags_if_idle`, `shim_l2c_state`
  - `shim_acl_disconnect`, `shim_set_default_policy`, `shim_mark_peer_authenticated`
  - `shim_install_auth_complete_hook`
  - `shim_hci_command(opcode, params, len, cb)`, `shim_read_visibility`
  - debug only: `shim_debug_set_congested`, `shim_debug_pm_pending`
- `debug_hook.c` (only when `PROCON_DEBUG_LOG`): today's `dbg_vprintf`, writing into a FreeRTOS no-split ring buffer
  created by `shim_debug_log_start(bytes)`. Rust drains it with `xRingbufferReceive` through the raw bindings.
- Why not Rust: the functions dereference `tACL_CONN`, `tBTM_PM_MCB`, `tHID_CONN`, `tL2C_LCB`, `btm_cb`, `l2cb`
  and `hd_cb`. Their layouts depend on Kconfig options (`#if` members). Only a compiler that sees the same headers
  and sdkconfig gets the offsets right. In C the file is 326 lines and was verified against IDF 5.5.3 source. A
  Rust copy would need bindgen over private headers with bitfields and config-dependent members, and every
  IDF patch release could silently move a field.
- **Rule:** no project logic in the shim. Each function is one stack operation, as today. Timing, retries and
  decisions stay in Rust (`core::bridge`).

### 3.4 FFI and Bluedroid callbacks

- `fw::bt::bluedroid::ffi` is the only Bluetooth module with `unsafe`. It defines `unsafe extern "C" fn` callbacks
  for `esp_bt_hid_device_register_callback`, `esp_bt_gap_register_callback` and `esp_sdp_register_callback`, and
  the `shim_run` trampolines.
- A callback copies what it needs out of the C union into a safe `HidEvent`/`GapEvent` value on the stack. Interrupt
  data is up to 64 bytes in a fixed array; longer data is truncated and counted. Then it calls `core::bridge`.
  Nothing is allocated, nothing blocks except the short `pro` mutex (as in C), and nothing panics. Release builds
  use `panic = "abort"`, so a panic resets instead of unwinding into C.
- `shim_run` posts a BTC message. The Rust side passes a `static extern "C" fn` per operation and a `usize` operation
  code as the argument (no boxes, no captures). Operations: `ApplyPolicy`, `EnforceSniff`, `WatchRepair`,
  `WatchDisconnect`, `ResetHidFlags`, and the debug operations.
- BTC context code (all `hidd_cb` handling) may call `esp_bt_hid_device_send_report` (0x21 replies), as C does.
- The SDP strings are `static mut [u8; 50]` zero-padded buffers (F31). The descriptor is
  `static HID_DESC: [u8; 170]` with a const length assertion.
- **The BTC task stack is a risk** (C: 4096). Rust `core::fmt` in LOG formatting on the BTC task uses more stack than
  `vsnprintf` does. Decided: `CONFIG_BT_BTC_TASK_STACK_SIZE=6144` in the Rust `sdkconfig.defaults` (8192 in the Rust
  `sdkconfig.debug`: the C debug build adds 2048 to its 4096 for the trace, the Rust one adds the same 2048 to 6144).
  The debug build logs the high-water mark of every task once 10 s into streaming (`stack hw: ...`, including the
  Bluedroid tasks `BTC_TASK`, `BTU_TASK` and `hciT`). `hciT` has only 2560 bytes, so the answer of a raw HCI command
  is queued there and the manager task formats the LOG line. Checked in H17.

### 3.5 Build tooling (versions checked on crates.io and GitHub, 2026-12-01)

| Tool / crate | Version | Use |
|---|---|---|
| esp toolchain (esp-rs/rust-build) | `1.100.0.0` (2026-11-10) | Xtensa rustc. Needed: upstream Rust has no Xtensa target |
| `espup` | `0.19.0` (2026-10-27) | Installs the esp toolchain: `espup install --targets esp32 --toolchain-version 1.100.0.0 --std` |
| `ldproxy` | `0.3.5` (2026-07-16) | Linker proxy for esp-idf-sys builds: `cargo install ldproxy --version 0.3.5 --locked` |
| `esp-idf-sys` | `0.39.0` (2026-11-23) | Raw bindings, IDF build (native builder). Supports IDF 5.5.x since 0.37.0 |
| `esp-idf-hal` | `0.48.0` (2026-11-23) | UART, GPIO, thread spawn config, task notification (its `critical-section` feature is not used, see K6) |
| `esp-idf-svc` | `0.54.2` (2026-11-26) | NVS (`EspNvs`), `esp_timer` service, logger (debug build). Not its Bluetooth wrappers |
| `embuild` | `0.33.7` (2026-10-20) | `build.rs`: `embuild::espidf::sysenv::output()` |
| `espflash` / `cargo-espflash` | `4.7.0` (2026-10-29) | `save-image` and `partition-table` in CI; library in the app (same version as today) |
| ESP-IDF | `v5.5.3` pinned (latest 5.5.x is v5.5.6, 2026-10-16) | Same Bluedroid as the shipped C firmware. An IDF upgrade is a later, separately hardware-tested change |
| `esp-rs/xtensa-toolchain` action | `v1.7.0` (2026-04-20) | Optional in CI; decided: plain `cargo install espup` plus a cache, one mechanism locally and in CI |
| `critical-section` | `1.2.0` | Portable critical sections in `procon-fw-core` |
| `cc` | `1.12.0` | Differential tests only (`c-parity`) |
| `toml` | `1.2.3` (MSRV 1.85) | `procon-boards` |

The three esp-idf crates are released together. Pin all three exactly (`=0.39.0`, `=0.48.0`, `=0.54.2`) and update them
together.

#### 3.5.1 `firmware-rs/rust-toolchain.toml`

```toml
[toolchain]
channel = "esp"            # installed by: espup install --toolchain-version 1.100.0.0 --targets esp32 --std
```

#### 3.5.2 `firmware-rs/.cargo/config.toml`

```toml
[build]
target = "xtensa-esp32-espidf"

[target.xtensa-esp32-espidf]
linker = "ldproxy"
runner = "espflash flash --baud 460800"     # never --monitor: UART0 carries the binary protocol
rustflags = ["--cfg", "espidf_time64"]

[unstable]
build-std = ["std", "panic_abort"]

[env]
MCU = "esp32"
ESP_IDF_VERSION = "v5.5.3"
ESP_IDF_TOOLS_INSTALL_DIR = "global"        # ~/.espressif: shared and cacheable
ESP_IDF_SDKCONFIG_DEFAULTS = "sdkconfig.defaults"
PROCON_BOARD = "esp32-devkit"
```

`.cargo/debug-log.toml` (used with `--config .cargo/debug-log.toml`) sets
`ESP_IDF_SDKCONFIG_DEFAULTS = "sdkconfig.defaults;sdkconfig.debug"` and `build.target-dir = "target-debuglog"`. The two
IDF configurations then do not rebuild each other.

#### 3.5.3 `firmware-rs/Cargo.toml` (sketch)

```toml
[package]
name = "procon-firmware"
version = "0.4.0"            # firmware version; INFO and the boot LOG use it
edition = "2021"
license = "GPL-3.0-only"
publish = false

[features]
default = []
debug-log = ["procon-fw-core/debug-cmds"]   # trace via LOG frames + debug commands 0x70..0x77

[dependencies]
procon-fw-core = { path = "../app/crates/procon-fw-core" }
procon-protocol = { path = "../app/crates/procon-protocol", default-features = false }
esp-idf-sys = { version = "=0.39.0", features = ["binstart"] }
esp-idf-hal = { version = "=0.48.0" }   # no "critical-section" feature: the firmware has its own (critical.rs, K6)
critical-section = "1.2"
esp-idf-svc = { version = "=0.54.2", default-features = false, features = ["std", "alloc", "nvs"] } # exact feature names: to verify in WP9

[build-dependencies]
embuild = "=0.33.7"
procon-boards = { path = "../app/crates/procon-boards" }

[profile.release]
opt-level = "s"
lto = "fat"
codegen-units = 1
panic = "abort"
debug = false

[profile.release.package.esp-idf-sys]
opt-level = 1                # esp-idf-sys forwards its opt-level to the IDF: 1 = -Og, as the C firmware (C8)

[profile.dev]
opt-level = "s"              # the debug profile is never flashed for tests; kept small anyway
```

#### 3.5.4 `build.rs`

- `embuild::espidf::sysenv::output()`.
- Read `../boards/$PROCON_BOARD/board.toml` through `procon-boards`. Fail if the board is unknown, if its
  `firmware.crate` is not `procon-firmware`, or if its `firmware.features` differ from the enabled
  `CARGO_FEATURE_*` set.
- Write `OUT_DIR/board.rs`: `BOARD_ID`, UART number and pins, link baud, optional status LED, chip family.
- Write `OUT_DIR/tunables.rs`: every `PROCON_*` environment variable that matches a `core::tunables` field
  overrides the default, range-checked (F08). Unknown `PROCON_*` names fail the build.
- `PROCON_DEBUG_HOST=48:F1:..` (debug builds only) becomes `DEBUG_HOST: Option<[u8; 6]>`.
- `PROCON_GIT` becomes the INFO build tag (CI sets it to the short sha, plus `-dirty`).

#### 3.5.5 `sdkconfig.defaults` (Rust)

Copy `firmware/sdkconfig.defaults` line for line (F07), then add:

```
CONFIG_BT_BTC_TASK_STACK_SIZE=6144     # Rust formatting on BTC (3.4); C value 4096
CONFIG_ESP_MAIN_TASK_STACK_SIZE=8192   # Rust main does the boot sequence
CONFIG_PTHREAD_TASK_STACK_SIZE_DEFAULT=4096
CONFIG_ESP_TIMER_TASK_STACK_SIZE=3584  # IDF default; listed so it is not lowered by accident
```

The partition table is not configured through sdkconfig. It is produced from the board's `partitions.csv` at
staging (3.5.6). The app reads its partitions from flash at run time, so the build needs no table.

#### 3.5.6 Producing the three images

1. `cargo build --release` produces the ELF `target/xtensa-esp32-espidf/release/procon-firmware`.
2. App image: `espflash save-image --chip esp32 --flash-size 4mb --flash-mode dio --flash-freq 40mhz <elf> firmware.bin`.
   Acceptance: header bytes 2..3 equal those of the C `firmware.bin` (same mode, size and frequency).
3. Partition table: `espflash partition-table ../boards/esp32-devkit/partitions.csv --to-binary -o partitions.bin`.
   Acceptance: SHA-256 equals the C build's `partitions.bin`,
   `a11982a2601a607baadac94c0f21fdb7fdbf910249ed5ba58af40be62c2ee98a` (from the staged manifest).
4. Bootloader: the `bootloader.bin` that esp-idf-sys builds. It is under
   `target/xtensa-esp32-espidf/release/build/esp-idf-sys-*/out/build/bootloader/bootloader.bin`. WP9 confirms the
   path and copies the file with a stable name. Acceptance: its IDF version string reads `v5.5.3`.

`firmware-rs/scripts/images.sh` (bash, CI and WSL) and the `stage` example consume the three files.

#### 3.5.7 CI caching

```yaml
- uses: actions/cache@v6
  with:
    path: |
      ~/.rustup/toolchains/esp
      ~/.cargo/bin/espup
      ~/.cargo/bin/ldproxy
      ~/.cargo/bin/espflash
      ~/.espressif
      firmware-rs/target
    key: fwrs-${{ runner.os }}-esp1.100.0.0-idf5.5.3-${{ hashFiles('firmware-rs/Cargo.lock', 'firmware-rs/sdkconfig.*', 'boards/**') }}
    restore-keys: fwrs-${{ runner.os }}-esp1.100.0.0-idf5.5.3-
```

Steps:

1. Install with `cargo install espup@0.19.0 ldproxy@0.3.5 espflash@4.7.0 --locked`. Skip any already in the cache.
2. Run `espup install --targets esp32 --toolchain-version 1.100.0.0 --std --export-file $HOME/export-esp.sh`.
3. Run `. $HOME/export-esp.sh` in every later step.

A cold build downloads the IDF and tools (about 1.5 GB). A warm build is a few minutes.

**Windows developers:** the ESP-IDF native build hits path-length limits. `firmware-rs/README.md` tells them to build in
WSL or with a short `CARGO_TARGET_DIR` (for example `C:\t`). The app and `procon-fw-core` build on Windows as
today.

### 3.6 Task and priority model, timing

Same tasks, cores and priorities as the C firmware (D8), as Rust `std::thread`s. Each is spawned after
`esp_idf_hal::task::thread::ThreadSpawnConfiguration { name, stack_size, priority, pin_to_core: Some(Core::Core1), .. }.set()`.

| Task | Core | Prio | Stack (C → Rust) | Role | Wake source |
|---|---|---|---|---|---|
| `link_rx` | 1 | 6 | 4096 → 6144 | Install the UART driver (F10), read, parse, PONG, store INPUT, COMMAND/CONFIG to the core | UART read with 10 ms timeout |
| `bt_send` | 1 | 8 | 4096 → 6144 | `core::bridge::SendPacer::step(now)` → wait or build and send | Task notification (INPUT end, timer, wake). Bits are not used: every wake re-evaluates, as in C |
| `bt_mgr` | 1 | 4 | 4096 → 8192 | `ConnManager::poll(now)` every 200 ms or on notify: NVS, connect, forget, wake, CoD enforce and relatch, sniff enforce, watchdog | `ulTaskNotifyTake` with 200 ms timeout |
| `bt_status` | 1 | 3 | 2048 → 4096 | STATUS, STATS, sniff log every 1 s | 1 s delay |
| `dbg_log` (debug) | 1 | 2 | 3072 → 4096 | Drain the shim ring buffer into LOG frames | Ring buffer receive, 500 ms |
| Bluedroid BTC/BTU, controller, `esp_timer` | 0 | 18/19/IDF | IDF | Stack and timers | IDF |

**Timer:** `EspTaskTimerService::new()?.timer(move || notifier.notify(TIMER))` is created once, so the closure is
allocated once at boot. The send task calls `timer.after(Duration::from_micros(wait))`, which cancels and re-arms
(C: `esp_timer_stop` + `esp_timer_start_once`). Then it waits on the notification with a bound of
`max(gap, wait) + 20 ms` in ticks (1 ms tick).

**Clock:** `core::time::Us32` is a `u32` microsecond newtype with wrapping arithmetic only, from
`esp_timer_get_time() as u32`. `Ms32` is the same for milliseconds. Every difference goes through
`Us32::since(earlier) -> i32` (C: `(int32_t)(a - b)`).

**Shared state** (C → Rust):

- `volatile` flags → `AtomicBool`/`AtomicU32` with `Relaxed` or `Acquire`/`Release` where C relied on ordering
  (closing before disconnect).
- The three `portMUX` spinlocks (input, stats, pace) → one `critical_section::Mutex<RefCell<..>>` each (the
  `critical-section` implementation is the firmware's own, `src/platform/espidf/critical.rs`: one IDF spinlock
  critical section, `xPortEnterCriticalTimeout` / `vPortExitCritical`, interrupts masked, the C firmware's
  `portENTER_CRITICAL`. esp-idf-hal's own implementation is one global FreeRTOS recursive mutex; it cost about
  100 us per report in the WP16 hardware run (K6) and is not used. Every section is under 64 bytes of copy and
  calls no stack, NVS or UART function).
- `s_pro_mutex` (FreeRTOS mutex) → `std::sync::Mutex<ProState>` (pthread mutex = FreeRTOS mutex with priority
  inheritance), never held across `esp_bt_hid_device_send_report` (as C).
- Manager request flags → the same atomics, not a queue (D8: same coalescing semantics).

### 3.7 Hot-path rules (firmware)

The hot paths are `link_rx`, `bt_send` and every Bluedroid callback.

1. **No allocation.** Every buffer is static or on the stack. The debug build installs a counting
   `#[global_allocator]` wrapper. It counts allocations made while the current task is one of the hot tasks, and
   the count is logged with the stack high-water marks (H17 expects 0 after 60 s of streaming).
2. **No formatting per report.** LOG only on state changes, as C. `core::log::LineBuf<120>` implements
   `core::fmt::Write` with silent truncation.
3. **Wrapping time arithmetic only**, through `Us32`/`Ms32`. `procon-fw-core` sets
   `#![deny(clippy::arithmetic_side_effects)]` in `time.rs`, `pace.rs` and `watch.rs`. Debug host tests run with
   overflow checks, so an unintended overflow fails a test.
4. **No panics on the hot path.** Fixed-size arrays with constant indices. `#![deny(clippy::indexing_slicing)]` in
   `report.rs`, `esp_parser.rs`, `pace.rs` and `stats.rs`. `get()` where an index is computed.
5. **No lock across a stack call.** Build under the `pro` mutex, send outside it (C comment, `bt_hid.c:599`).
6. **Critical sections only for copies of 64 bytes or less**, never around a FreeRTOS or Bluedroid call.
7. **Integer math only** in report and pace code (port of the C integer formulas: `scale_i16` uses i64 with
   rounding half away from zero).
8. **Speed target:** STATS wait and enqueue averages and PING RTT equal to or better than the C baseline measured in
   the same session (H06, H16). The IDF's C code is `-Og` in both builds; the Rust release build's own code is `opt-level="s"` with fat LTO. If a
   number is worse by more than 10 %, try `opt-level=3` for `procon-fw-core` through `[profile.release.package]`.

### 3.8 Flash and NVS compatibility: pairings survive the switch

| Item | How it stays compatible | Proof |
|---|---|---|
| Partition table | Same CSV; `partitions.bin` byte-identical (3.5.6) | WP9 sha check |
| Bootloader | IDF v5.5.3 bootloader, same flash mode, size and frequency | WP9 header check, H01 |
| App offset and size | 0x10000, ≤ 0x180000; size budget in 3.10 | `firmware-flash` checks |
| NVS format | Same IDF release, so the same NVS page format; `nvs_flash_init` behaviour F01 | H02 |
| Project keys | Namespace `procon`; `bdaddr`/`host` as 6-byte blobs (`EspNvs::get_raw/set_raw` → `nvs_get_blob/nvs_set_blob`), `c_*` as u16 (`get_u16/set_u16`) | H02, H15 |
| Bluedroid bonds | Stored by Bluedroid itself (same IDF and same Kconfig: `CONFIG_BT_HID_REMOVE_DEVICE_BONDING_ENABLED` etc. copied) | H02: the Switch reconnects with no new pairing |
| Our BD address | Same `bdaddr` value, same base-MAC-minus-2 rule (F45), so the Switch sees the same controller | H02: the `bd addr` LOG line equals the C one |
| Normal flash | Never writes `nvs` (existing `firmware-flash` rule, kept per board through `protect` regions) | existing tests |

**Rollback:** flashing the C 0.3.0 image back (bundled in the app until WP14) keeps NVS too. HW-B records a rollback
test (H23).

### 3.9 Debug build

- `cargo build --release --features debug-log --config .cargo/debug-log.toml`. It differs from the normal build only
  in the sdkconfig layer, the shim hook, the drain task and the debug commands (F80, F81).
- CI uploads it as the artifact `firmware-<board>-debug-log`. It is not in the release zip and not embedded in the
  app.

### 3.10 Size budget

| Image | C (today) | Rust budget | Limit |
|---|---|---|---|
| `firmware.bin` | 583,328 B | ≤ 1,100,000 B (estimate: Bluedroid and IDF as in C, plus Rust std and core, 150-400 KB) | 1,572,864 B (0x180000) |
| `bootloader.bin` | 18,320 B | ≈ the same | 28,672 B (0x7000) |

CI prints the sizes and fails above the limit. A warning appears above the budget.

### 3.11 Migration plan

1. **Foundations** (WP2, WP3, WP5, WP10, WP12): protocol crate, boards, core logic, host parity (ported, differential and
   simulation tests). The C firmware is untouched except INFO (WP6).
2. **Rust firmware build** (WP9, WP13): it compiles in CI per board, with an artifact. It is never bundled in the app.
   It is flashable through "Flash from file".
3. **Removal branch prepared** (WP14): deletes the C firmware, renames `firmware-rs/` to `firmware/`, switches staging
   to the Rust images. Not merged.
4. **Hardware session** (WP15, WP16): baseline on C, then the parity checklist on Rust over the same NVS. If it
   passes, merge WP14 and smoke-test the merged bundle in the same session. If it fails, the C firmware stays
   shipped and fix packages follow.

### 3.12 Parity test plan

#### 3.12.1 Ported Unity tests (137)

| Unity file | Cases | Rust home | Test module |
|---|---|---|---|
| `test_frame_parser.c` | 18 | `procon-protocol` | `esp_parser::tests` |
| `test_link_watch.c` | 10 | `procon-fw-core` | `watch::tests` |
| `test_pace.c` | 47 | `procon-fw-core` | `pace::tests` (including the alignment simulation with 50-150 µs latency and 4 ms ± 200/400 µs input) |
| `test_pro_report.c` | 40 | `procon-fw-core` | `report::tests`, `spi_image::tests` |
| `test_rt_config.c` | 9 | `procon-fw-core` | `rtcfg::tests` |
| `test_stats.c` | 13 | `procon-fw-core` | `stats::tests` |
| **Total** | **137** | | |

- Test names keep the Unity name in snake case (`test_gap_wait_after_wrap` → `gap_wait_after_wrap`).
- `app/crates/procon-fw-core/UNITY_MAP.md` lists every Unity name next to its Rust test. The test `unity_map_complete`
  reads every `RUN_TEST(name)` from `firmware/test/**/*.c` (until WP14; then from the frozen list
  `tests/unity_tests.txt`) and fails on a missing entry.
- Asserted values are copied, never recomputed.

#### 3.12.2 Differential tests C vs Rust (until WP14) and frozen C fixtures (forever)

- The feature `c-parity` of `procon-fw-core` (Linux CI only; needs gcc) compiles the pure C modules with `cc` from
  `firmware/src`: `crc8.c`, `frame_parser.c`, `spi_image.c`, `pro_report.c`, `rt_config.c`, `pace.c`,
  `bridge_stats.c`, `link_watch.c`. It binds them in `tests/c_parity/ffi.rs`, which is test-only `unsafe`, allowed by
  `#![cfg_attr(test, allow(unsafe_code))]` in that test crate only.
- proptest, at least 10,000 cases per property, compares the outputs:
  - `pace_*` functions over random times, including wrap;
  - `pro_build_full` over random inputs, gyro modes and elapsed values;
  - `pro_handle_output` over random subcommand reports;
  - `spi_image_read` over the whole address space;
  - `frame_parser` against `EspParser` on random byte streams with injected frames;
  - `stats_pack`, txq sequences, `link_watch_poll` sequences, `rtcfg_*`.
- `cargo run -p procon-fw-core --features c-parity --example freeze-c` writes
  `tests/golden/c_parity_<module>.json`: seeded inputs and C outputs, the same JSON style as today's goldens.
  `tests/c_frozen.rs` replays them without C. Their SHA-256 is pinned like the other goldens (7.1). After WP14 deletes
  the C code, these fixtures keep the C behaviour as the oracle.

#### 3.12.3 Host simulation of the whole core (WP12)

`procon-fw-core` feature `testkit` provides:

- `FakeClock`;
- `FakeHost` (records frames to the PC);
- `FakeStack` (implements the hal traits, records calls, can refuse sends, report BUSY, drop links);
- `FakeSwitch` (drives the handshake from the subcommand order measured on a Switch 2: 0x02, 0x08, SPI reads,
  0x03 0x30, 0x04, 0x40, 0x30 lights=1, 0x48, 0x21).

Scenarios (`tests/sim.rs`), each with exact expectations:

| ID | Scenario | Expected |
|---|---|---|
| S01 | Boot, no host | Frames in order: RUMBLE neutral, INFO, LOG boot line, LOG settings, …, STATUS 0→1; scan action "connectable + general discoverable" |
| S02 | Fresh pairing + handshake | STATUS 1→3→4; LOG `connected to ...` then `handshake done, streaming 0x30: min gap 6 ms, mode 1`; 0x21 replies byte-equal to the frozen C fixtures; the 66 ms cadence before streaming |
| S03 | Streaming 10 s at 250 Hz ± 200 µs, gap 6, mode 1 | 124..=126 accepted each second; wait average < 400 µs; no two sends closer than 6000 µs |
| S04 | Refusal spell of 150 ms | One doubling (6→12), LOG `send refused (status 1 reason 8), gap now 12 ms`, recovery after 400 ms with `no refusal for 400 ms, gap back to 6 ms`; failed call → 45 ms hold |
| S05 | Rumble | Forwarded on change only; the cache is cleared after a neutral RUMBLE |
| S06 | CONFIG keys | Exact `cfg` LOG texts; out of range rejected; reset; back-off ended by a gap change; NVS writes only from mgr |
| S07 | Sniff | Pause 250 ms on the first entry before streaming; after streaming with sniff=0, an `EnforceSniff` operation every 400 ms while the interval ≠ 0, LOG for the first 10 tries |
| S08 | Sleep / wake | Subcommand 0x06 arg 0 → closing, disconnect, idle state 0; buttons 0x40/0x80 do not wake; button A wakes; give-up after 30 s |
| S09 | CoD enforcement | A BTM CoD of 0x000508 → rewrite + relatch 150 ms later; LOG once |
| S10 | Forget | Command 0x01 → NVS host erased, VC unplug, bonds removed, pairing; a 3 s timeout → restart action; three auth failures → forget |
| S11 | HID flag reset order | `ResetHidFlags` posted before every `connect` call |
| S12 | Watchdog | Link up with 0 accepted → repair at 1.5 s, disconnect at 2.5 s, restart at the second strike or at 4.5 s; 10 reports per window resets |
| S13 | Connect retries | Delays 1.5, 1.5, 3, 3, 3, 5 s; 12 s stuck → retry; 5 BUSY → restart; a non-BUSY breaks the run |
| S14 | Input timeout | 100 ms without INPUT → neutral report and LOG; INPUT again → `input: active` |
| S15 | INFO | COMMAND 0x03 → INFO frame byte-equal to section 4.4 for the test identity |

#### 3.12.4 Hardware parity checklist (WP15 baseline on C, WP16 on Rust)

Setup:

- The user's Elegoo ESP32 on COM3, the Switch 2, the SCUF Omega receiver (PS5 mode), the app (release build with
  WP6/WP7/WP11 merged).
- Baseline (WP15): the C firmware 0.3.0 with INFO, flashed **without** erasing NVS. The C numbers below are recorded
  in `docs/PARITY.md`.
- Rust run (WP16): the Rust firmware flashed over it, again without erasing.

Pass = every "must" item passes. "Equal" means within ±10 % of the C baseline, or better.

| ID | Item | Pass criterion |
|---|---|---|
| H01 | Boot | App shows INFO: board `esp32-devkit`, implementation Rust, version 0.4.0; LOG has the boot line, `settings: ...`, `bt: sleep_disable 0x0 ...`, `auth-complete hook installed`; neutral RUMBLE seen (must) |
| H02 | NVS survives C→Rust | No pairing needed: STATUS 2→3→4 within 15 s of boot; `bd addr` LOG equals the C value; a `gap=8` set on C reads 8 in STATS (must) |
| H03 | Discoverability | After Pair: `class of device 0x002508`, `hci 0x0C39 status 0x00: 01 33 8B 9E`, `hci 0x0C23 status 0x00: 08 25 00`; `python tools/bt_inquiry.py --find "Pro Controller"` exits 0 with CoD 0x002508 (must) |
| H04 | Fresh pairing (Change Grip/Order) | `auth ok`, handshake subcommands logged, STATUS 4 with player light 1, L+R accepted (must) |
| H05 | Re-auth race regression | 10 reconnections (ESP32 reset ×5, debug `procon_input --command 77@5` ×5): 10/10 reach STATUS 4; no `acl disconnected, reason 0x113` (Bluedroid's `0x100 | HCI reason 0x13`) within 10 s of OPEN (must) |
| H06 | Streaming defaults, 5 min | accepted 124-126/s, refused 0, effective gap 6, sniff interval 0 after `handshake done`; wait and enqueue averages equal to or better than C (must) |
| H07 | Gap sweep 4/6/8, 60 s each | Rates and refusals within the C table ranges (114 / 125 / ~186) (must for 6 and 8; info for 4) |
| H08 | Sniff | `sniff=1`: interval 24 slots, ~65/s; `sniff=0`: active, and any enforcement lines resolve within 2 tries (must) |
| H09 | Watchdog (debug build) | Command 0x75 → `watchdog: link stuck, repair: HID congested flag was set, cleared` and streaming within 2 s; 0x74 → repair, disconnect, restart sequence with the exact LOG lines (must) |
| H10 | Congested-flag fixes (debug) | 0x76 toggles; with fixes on, 5 abrupt disconnects (0x77) give 0 stuck reconnections (should) |
| H11 | Sleep / wake | Switch sleep → STATUS 0, no paging for 60 s; button press → STATUS 2 → 4; no answer → idle after 30 s (must) |
| H12 | Forget / unplug | Pair command → neutral RUMBLE, STATUS 1; removing the controller on the Switch → `Switch unplugged us; waiting for pairing` (must) |
| H13 | Rumble | Switch vibration test → RUMBLE frames, DualSense or app motor display reacts (should; the Omega has no motors) |
| H14 | Gyro | Motion controls in a game or the controller test: tracks, no drift at rest; modes 0/1/2 behave as documented (must) |
| H15 | CONFIG | Every key: exact `cfg` replies, rejection, reset; values survive a reboot (must) |
| H16 | PING RTT | App Latency, 60 s: RTT mean equal to or better than C (must) |
| H17 | Long run 30 min + resources | No drop, no restart; debug build: `stack hw` above 1 KB margin on every task; hot-task allocation count 0 (must) |
| H18 | BUSY restart | Not forced (no reliable trigger); covered by S13 (info) |
| H19 | UART health | 5 min at 250 Hz: no `link: dropped` lines after boot (must) |
| H20 | Debug trace | `BT_*` lines appear at boot, stop 2.4 s into streaming, resume on a drop (must for the debug build) |
| H21 | Touchpad offsets (Omega 3A29) | Raw report view while dragging: the touch block found and the quirk table confirmed or corrected (must, WP15) |
| H22 | Board detection and flashing | No firmware → "Detect board" reports ESP32, revision, 4 MB, MAC; flashing picks `esp32-devkit`; INFO read without a reboot after the flash (must) |
| H23 | Rollback | Flash C 0.3.0 back without erase: reconnects without pairing; then Rust again (must) |
| H24 | Merged bundle smoke (after WP14 merge) | App "Flash bundled firmware" → Rust 0.4.0 → STATUS 4 with the Switch (must) |

---

## 4. Protocol change: revision 2 (COMMAND 0x03, INFO 0x25)

### 4.1 COMMAND 0x03: request INFO

Adds a row to the COMMAND table: `0x03 | Send an INFO frame now`.

Frame: `A5 5A 11 01 03 D5`.

### 4.2 INFO 0x25 (ESP32 → PC), len = 20 + n + m

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | INFO layout version, 1 |
| 1 | 1 | Implementation: 1 = C firmware, 2 = Rust firmware |
| 2 | 3 | Firmware version major, minor, patch |
| 5 | 1 | Build flags: bit 0 debug build, bit 1 built from a dirty tree; other bits 0 |
| 6 | 2 | Capabilities, u16 LE: bit 0 Classic HID device (always 1), bit 1 debug commands 0x70..0x77, bit 2 status LED; other bits 0 |
| 8 | 1 | Protocol revision implemented: 2 |
| 9 | 1 | Chip: 0 = ESP32 (classic); other values reserved for future families |
| 10 | 2 | Chip revision, u16 LE, major × 100 + minor (v3.1 = 301), from `esp_chip_info` |
| 12 | 6 | Bluetooth address, most significant byte first (as in the `bd addr` LOG) |
| 18 | 1 | Board id length n, 1..32 |
| 19 | n | Board id, ASCII `[a-z0-9-]`, equal to the `boards/<id>` folder name |
| 19 + n | 1 | Build tag length m, 0..32 |
| 20 + n | m | Build tag, printable ASCII (git short sha, optional `-dirty`) |

Sent once at boot (after the neutral RUMBLE, before the boot LOG) and on every COMMAND 0x03.

Rule for later revisions: fields are only appended. A PC reads the fields it knows, ignores trailing bytes, and
rejects INFO shorter than 20 + n + m. Strings are not NUL-terminated.

### 4.3 Compatibility

| PC | Firmware | Result |
|---|---|---|
| New app | New (C 0.3.0 or Rust) | The app sends COMMAND 0x03 at link ready and after every flash. INFO gives board, version and implementation |
| New app | Old (C 0.2.0) | No INFO within 1.5 s (3 requests 0.5 s apart). The app marks it "legacy firmware (protocol 1)", assumes board `esp32-devkit` (the only board before INFO), and takes the version from the boot LOG if it saw one. It hides the firmware's `command: unknown 0x03` reply from the user log |
| Old app (≤ 0.3.x) | New | INFO is an unknown type; `rx.rs` ignores it (`_ => {}`). COMMAND 0x03 is never sent. Nothing changes |

### 4.4 Example frames (CRC checked)

Rust firmware 0.4.0, board `esp32-devkit`, chip revision v3.1, BD address `7C:BB:8A:13:D7:21`, tag `8950b84`:

```
A5 5A 25 27 01 02 00 04 00 00 01 00 02 00 2D 01 7C BB 8A 13 D7 21 0C 65 73 70 33 32 2D 64 65 76 6B 69 74 07 38 39 35 30 62 38 34 7A
```

C firmware 0.3.0, same board and address, no tag:

```
A5 5A 25 20 01 01 00 03 00 00 01 00 02 00 2D 01 7C BB 8A 13 D7 21 0C 65 73 70 33 32 2D 64 65 76 6B 69 74 00 C6
```

These two frames become test vectors in `procon-protocol` (`info::tests`), in the C Unity test (WP6) and in S15.

### 4.5 PROTOCOL.md edits (WP2)

- New heading "Revision history": revision 1 (0.2.0) and revision 2 (this change).
- The COMMAND row 0x03.
- The INFO section above.
- The compatibility rule "INFO is optional for a firmware; a PC must work without it".
- The opening sentence names `app/` instead of `pc/`.

---

## 5. Part B: board framework

### 5.1 Concepts

- **Chip family**: a chip with its BT stack and flash method, for example `esp32` (Bluedroid, espflash). One
  **platform crate** implements the firmware hal traits for a family. Today that is `firmware-rs` for `esp32`.
- **Board**: a data file describing one product or a class of identical boards on a family. It names the chip, flash,
  USB bridges, link pins, LED and notes. One firmware image per board (it may equal another board's image).
- A new board on a supported family = one folder under `boards/` and nothing else. A new family = a platform crate
  plus, if needed, a flash method in the app (5.8, 5.9).

### 5.2 `boards/<id>/board.toml`, schema 1

```toml
schema = 1
id = "esp32-devkit"                       # = folder name, [a-z0-9-]{3,32}
name = "ESP32 DevKit (ESP32-WROOM-32)"
status = "supported"                      # supported | experimental | planned (planned: not built, not offered)
aliases = ["Elegoo ESP32 starter kit board", "ESP32-DevKitC", "DOIT ESP32 DevKit V1", "NodeMCU-32S"]
maintainers = ["@NoxLoveYa"]

[chip]
family = "esp32"                          # espflash chip name
cores = 2                                 # the image pins tasks to core 1: single-core ESP32 (SOLO) is not this board
min_revision = "1.0"                      # oldest chip revision tested (ESP32 v0.0 has known silicon errata); info only
bt_classic = true                         # required by the project; CI rejects false

[flash]
method = "espflash"                       # the only method the app implements now
min_size = "4MB"
mode = "dio"
freq = "40MHz"
baud = 460800
bootloader_offset = 0x1000
partition_table_offset = 0x8000
partitions = "partitions.csv"             # relative to this folder
app_partition = "factory"
protect = ["nvs", "phy_init"]             # partitions a normal flash must never write (erase only on request: "nvs")

[usb]                                     # hints only: these chips are on many boards
bridges = [
  { vid = 0x10C4, pid = 0xEA60, name = "CP210x" },
  { vid = 0x1A86, pid = 0x7523, name = "CH340" },
  { vid = 0x1A86, pid = 0x55D4, name = "CH9102" },
  { vid = 0x1A86, pid = 0x5523, name = "CH341" },
]
reset = "dtr-rts"                         # espflash default reset sequence works

[link]                                    # PROTOCOL.md link
uart = 0
tx_pin = 1
rx_pin = 3
baud = 921600

[firmware]
crate = "procon-firmware"                 # the platform crate that builds this board
features = []                             # cargo features for this board
build = true                              # CI builds it

[pins]                                    # optional
# status_led = { gpio = 2, active_high = true }   # not on every DevKit: left out until verified
boot_button = 0

[notes]
text = """
Any ESP32-WROOM-32 / WROVER board with a USB-UART chip on UART0 and 4 MB flash or more.
Tested: Elegoo ESP32 (CP2102).
"""
```

TOML integers in hex (`0x1000`) are valid TOML 1.0. `procon-boards` uses `serde(deny_unknown_fields)`.

### 5.3 `procon-boards` crate and CI validation

Contents:

- the types above and `Board::load(dir)`;
- `Registry::load(boards_root)`;
- `Registry::embedded()`: `include_str!` of every board file, generated by `build.rs` from `../../../boards/*/`, so the
  app carries the registry;
- the chip capability table;
- `match_detected(&DeviceFacts) -> Vec<Candidate>`.

Validation rules (each with a test and an error sentence):

1. `id` matches the folder and `[a-z0-9-]{3,32}`; ids are unique.
2. `schema == 1`; every required field present; unknown fields rejected.
3. `chip.family` is in the capability table with `bt_classic = true`, and the board says `bt_classic = true`.
4. `flash.method` is known (`espflash` today); `min_size` ≥ the end of the last partition.
5. `partitions.csv` parses (same parser as `firmware-flash` today); `app_partition` and every `protect` entry exist;
   no overlap between the bootloader, the table, the app and the protected regions; the app partition fits;
   `nvs` exists.
6. USB VID and PID non-zero; no duplicate pair within a board.
7. `link` pins valid GPIOs for the family (ESP32: 0..39, TX not 34..39 input-only).
8. `firmware.crate` known (`procon-firmware`); every feature exists in that crate's `Cargo.toml` (read as TOML).
9. `pins.status_led.gpio` is not a flash pin (ESP32: 6..11).
10. While the C firmware exists: `boards/esp32-devkit/partitions.csv` is byte-equal to `firmware/partitions.csv`.

CLI (examples): `cargo run --locked -p procon-boards --example boards -- check ../boards` and
`... -- matrix ../boards` (prints the CI matrix JSON of boards with `build = true` and status not `planned`).

Chip capability table (`procon-boards::chips`):

| espflash chip | BR/EDR | Message when no board matches |
|---|---|---|
| `esp32` | yes | "No board file matches this ESP32 (… cores, … flash)." |
| `esp32s2` | no radio BT | "ESP32-S2 has no Bluetooth. A Switch Pro Controller needs Bluetooth Classic: use a classic ESP32 board (ESP32-WROOM-32)." |
| `esp32s3`, `esp32c2`, `esp32c3`, `esp32c5`, `esp32c6`, `esp32c61`, `esp32h2` | BLE only | "<Chip> has Bluetooth LE only, not Bluetooth Classic, which a Switch Pro Controller needs. Use a classic ESP32 board (ESP32-WROOM-32)." |
| `esp32p4` | none | "ESP32-P4 has no radio." |
| esp32 with "Single Core" in features | yes | "This is a single-core ESP32 (ESP32-SOLO). The firmware runs its tasks on the second core and does not support it yet." |
| esp32 without "BT" in features | — | "This ESP32 has Bluetooth disabled in its eFuses." |

### 5.4 Firmware build per board

- `firmware-rs/build.rs` takes `PROCON_BOARD` (3.5.4). CI job `firmware-rs-build` runs a matrix from
  `procon-boards ... matrix`. Each entry:
  - `PROCON_BOARD=<id> PROCON_GIT=<sha> cargo build --release --features <board features>`
  - produces the three images (3.5.6) into `out/<id>/`
  - writes `out/<id>/build.json` (`board`, `version`, `git`, `impl: "rust"`, sizes)
  - uploads the artifact `firmware-<id>` (and the debug-log variant `firmware-<id>-debug-log`).
- Until WP14 the C job `firmware-build` uploads `firmware-esp32-devkit-c` in the same folder layout (WP8 adds a
  `build.json` step), so staging works the same for both implementations.

### 5.5 Release bundle and manifest schema 2

Bundle layout (also the app's `src-tauri/firmware/` and the release zip `Procon-Bridge-firmware-<version>.zip`):

```
manifest.json
esp32-devkit/bootloader.bin
esp32-devkit/partitions.bin
esp32-devkit/firmware.bin
```

`manifest.json`:

```json
{
  "schema": 2,
  "impl": "rust",
  "version": "0.4.0",
  "git": "1a2b3c4",
  "protocol": 2,
  "boards": [
    {
      "id": "esp32-devkit",
      "chip": "esp32",
      "flash_size": "4MB",
      "segments": [
        { "file": "esp32-devkit/bootloader.bin", "offset": 4096,  "sha256": "…" },
        { "file": "esp32-devkit/partitions.bin", "offset": 32768, "sha256": "…" },
        { "file": "esp32-devkit/firmware.bin",   "offset": 65536, "sha256": "…" }
      ]
    }
  ]
}
```

Rules:

- **Offsets are never trusted from the manifest alone.** `firmware-flash` checks every segment against the board's
  layout from the embedded registry (the bootloader offset, the table offset, the app partition offset from the
  board's CSV), and checks that no segment overlaps a `protect` region.
- **Schema 1 is still read.** Today's single-board file reads as one board `esp32-devkit` with `impl` unknown, so a
  folder from an older build or the 0.2.0 release still flashes ("Flash from file").
- **`stage` replaces `stage-firmware.ps1`.** `cargo run -p firmware-flash --example stage -- --from <artifacts>
  --to src-tauri/firmware [--check]` reads every `firmware-<id>/build.json`, copies the images, and writes the
  manifest. `--check` verifies an existing bundle and writes nothing.
- **`src-tauri/build.rs` is manifest-driven.** It parses `manifest.json` (schema 2 only, plain `serde_json`) and
  generates one `include_bytes!` per segment. A missing bundle still means "Flash from file only".

### 5.6 App detection

Flow (in `bridge-core::supervisor`; espflash calls run on the `flash-worker` thread through a new
`FlashRunner::detect`):

```
port candidates = union of usb.bridges of all boards (replaces the SERIAL_VIDPIDS list in discovery.rs)
open port, wait for STATUS (existing NO_FIRMWARE_AFTER logic)
├── STATUS arrives
│     send COMMAND 0x03 (resend twice, 0.5 s apart)
│     ├── INFO: board id known   → BoardSource::Firmware, version, impl, capabilities
│     ├── INFO: board id unknown → shown as is; bundled flashing needs an override
│     └── no INFO in 1.5 s       → legacy (protocol 1): board esp32-devkit assumed, version from the boot LOG if seen
└── no STATUS (existing banner "no bridge firmware")
      [Detect board] → release the port → espflash connect (chip = None) → device_info() → hard reset
                     → classify (5.3) → BoardSource::Detected | Unsupported(message)
                     → reopen the port for the bridge
```

- Detection also runs automatically as the first step of every flash job (5.7). It is never started while streaming
  unless the user clicks "Detect board". The UI warns: "The ESP32 restarts twice; the Switch link drops for a few
  seconds."
- `DeviceFacts` = `{ chip, revision, flash_size, features, mac, crystal }` from espflash 4.7.0 `DeviceInfo`
  (checked: `chip`, `revision: Option<(u32,u32)>`, `crystal_frequency`, `flash_size`, `features: Vec<String>`,
  `mac_address: Option<String>`).
- **Board choice order:** user override (`Settings.devices.board: Option<String>`, `None` = auto) → firmware INFO →
  detection → the only board in the registry whose USB bridges include the port's VID:PID. The state carries
  `board: { id, name, source: "override"|"firmware"|"detected"|"assumed" }`.

### 5.7 Image choice, override, flashing

- Firmware panel shows a **Board card**: the chosen board with its source; "Detect board"; an override select (Auto plus
  every registry board); for detection, the chip facts (`ESP32 v3.1, 4 MB, 2 cores, MAC …`).
- **Unsupported chip:** the Flash buttons are disabled and the message from 5.3 is shown.
- **Flash job**, generalising the existing `run_plan`:
  1. Build the plan from the manifest entry of the chosen board, the board's layout and the erase choice.
  2. Connect.
  3. `device_info()`.
  4. Check against the board: family, cores, flash ≥ `min_size`, "BT" feature. This replaces `is_esp32()`.
  5. Refuse before any write with the 5.3 message.
  6. Erase `nvs` only if asked.
  7. Write the segments.
  8. Verify.
  9. Hard reset.
  10. The supervisor reopens the port and sends COMMAND 0x03, so the version shows without waiting for a reboot (C10).
- **Override:** a board chosen by override is still checked against the chip. A mismatch is refused, never forced.
  There is no "force" button: an image for another chip cannot work.
- **"Flash from file":** a folder or zip with `manifest.json` (schema 1 or 2) picks the chosen board's entry; three
  loose files or a merged image flash with the chosen board's layout (today's behaviour, now per board).

### 5.8 Firmware hal and trait boundaries

In `procon-fw-core::hal` (all `no_std`):

```rust
pub trait Clock { fn now_us(&self) -> Us32; fn now_ms(&self) -> Ms32; }

pub trait HostLink {                       // framed, thread-safe, never blocks for long
    fn send(&self, ftype: u8, payload: &[u8]) -> bool;
    fn send_pong(&self, token: [u8; 4]);   // reads the clock with the TX lock held (F15)
}

pub trait Store {                          // NVS in namespace "procon"
    fn get_u16(&self, key: &str) -> Option<u16>;
    fn set_u16(&self, key: &str, v: u16) -> bool;
    fn get_addr(&self, key: &str) -> Option<[u8; 6]>;
    fn set_addr(&self, key: &str, v: [u8; 6]) -> bool;
    fn erase(&self, key: &str) -> bool;
    fn commit(&self) -> bool;
}

pub enum Visibility { Hidden, Connectable, Discoverable }      // the three scan modes of F53

pub trait HidDevice {                      // Classic HID device role of one BT stack
    fn send_report(&self, id: u8, body: &[u8; 48]) -> Result<(), StackError>;
    fn connect(&self, host: [u8; 6]) -> Result<(), StackError>;
    fn disconnect(&self) -> Result<(), StackError>;
    fn virtual_cable_unplug(&self) -> Result<(), StackError>;
    fn set_visibility(&self, v: Visibility);
    fn remove_all_bonds(&self);
    fn local_addr(&self) -> [u8; 6];
}

pub enum QuirkOp { ApplyPolicy, EnforceSniff, WatchRepair, WatchDisconnect, ResetHidFlags, ProbeController,
                   EnforceCod, RelatchScan, /* debug */ SetCongested, FakePmPending, StressFlip }

pub trait StackQuirks {                    // stack-specific repairs; a stack without them returns false
    fn run(&self, op: QuirkOp) -> bool { let _ = op; false }
}

pub trait System {
    fn restart(&self) -> !;
    fn reset_reason(&self) -> u8;
    fn status_led(&self, _on: bool) {}
}
```

- `core::bridge::Bridge<P: Platform>` (with `Platform` bundling the traits) holds the bt_hid.c logic as components:
  - `InputSlot`
  - `SendPacer`
  - `ConnManager`
  - `CodEnforcer`
  - `SniffEnforcer`
  - `Watchdog`
  - `StatusReporter`
  - `ProState` (behind the platform mutex)
- Platform tasks call `Bridge` methods (`on_input`, `on_input_end`, `send_step`, `mgr_poll`, `status_tick`,
  `on_hid_event`, `on_gap_event`, `on_command`, `on_config`). Every decision is inside `Bridge` and runs in the
  host simulation.
- **What a new family implements:** `Clock`, `HostLink`, `Store`, `HidDevice`, `StackQuirks` (may be empty: the
  Bluedroid repairs are Bluedroid-specific), `System`, plus its own tasks and timer.
- **Example, Pico W:** a `firmware-rp` crate with embassy-rp, the cyw43 HCI transport and BTstack (C, BR/EDR HID
  device) through FFI. Its board files say `chip.family = "rp2040"` / `"rp2350"`, `firmware.crate = "firmware-rp"`,
  `flash.method = "uf2"`. The app gains a `uf2` flash method (copy to the RPI-RP2 mass storage drive) in
  `firmware-flash` when that port exists. Until then `procon-boards` keeps `uf2` out of the known-method list, so
  such a board file fails CI.

### 5.9 `docs/BOARDS.md` (written in WP3)

Outline:

1. What a board is (5.1).
2. Requirements: Bluetooth Classic (BR/EDR) HID device; the chip table (5.3); why the S2/S3/C3/C6 cannot work;
   Pico W / Pico 2 W as a future family port.
3. "Add a board on a supported family" in 6 steps:
   1. Copy `boards/_template/` to `boards/<id>/`.
   2. Fill in `board.toml`.
   3. Add `partitions.csv` (copy `esp32-devkit`'s unless the flash differs; never move `nvs`).
   4. Run `cargo run -p procon-boards --example boards -- check ../boards`.
   5. Build: `PROCON_BOARD=<id> cargo build --release` in `firmware-rs/`.
   6. Flash with the app's "Flash from file", run the short hardware checklist (H01, H03, H04, H06, H19), and
      attach the results to the PR with the hardware test report form.
4. Field reference (every key of 5.2 with type, rules and example).
5. "Add a chip family": the hal traits (5.8), a platform crate, `procon-boards` capability entry, a flash method in the
   app, CI job.
6. CI checks a PR runs.
7. Template: `boards/_template/board.toml` (commented, `status = "planned"`, so CI validates its shape without building
   it; `_` prefix ids are only allowed for the template).

---

## 6. Part C: touchpad joystick mode (PC side only)

### 6.1 Touch data in the reports (verified against Linux `drivers/hid/hid-playstation.c`, master, 2026-12-01)

Touch point (both pads): 4 bytes `contact, x_lo, x_hi:4|y_lo:4, y_hi`:

- `active = (contact & 0x80) == 0`
- `id = contact & 0x7F`
- `x = x_lo | (b2 & 0x0F) << 8`
- `y = (b2 >> 4) | y_hi << 4`

These are `DS_TOUCH_POINT_X/Y` and `DS_TOUCH_POINT_INACTIVE BIT(7)`; DS4 uses the same macros.

| Pad and bus | Report | Common block at | Touch data | Points | Range |
|---|---|---|---|---|---|
| DualSense / Edge USB | 0x01, 64 B | `data[1]` | `data[33..41]` (common +32) | 2 | 1920 × 1080 (`DS_TOUCHPAD_WIDTH/HEIGHT`) |
| DualSense / Edge BT | 0x31, 78 B | `data[2]` | `data[34..42]` | 2 | 1920 × 1080 |
| DS4 USB | 0x01, 64 B | `data[1]` | `num = data[33]` (≤ 3); touch report k at `data[34 + 9k]` = `ts, p0[4], p1[4]` | 2 per report | 1920 × 942 |
| DS4 BT | 0x11, 78 B | `data[3]` | `num = data[35]` (≤ 4); report k at `data[36 + 9k]` | 2 per report | 1920 × 942 |
| SCUF in PS mode (`1B1C:3A27`) | 0x01, 64 B | `data[1]` | `data[32..40]` (common +31, **one byte early**) | 2 | 1920 × 1080 |
| SCUF Omega receiver (`1B1C:3A29`) | 0x01, 64 B | `data[1]` | **to verify (H21)**: start with +31 like 3A27 | 2 | 1920 × 1080 |

Sources:

- Linux `struct dualsense_input_report` (touch after `reserved2` at common +31), `struct dualshock4_input_report_usb/_bt`,
  `dualshock4_parse_report`: `num_touch_reports = min(num, ARRAY_SIZE)`, all reports processed in order, the last
  one newest.
- SCUF: pedjaaaaa/Scuf-Omega-PS5-for-PC (MIT, facts only), `Ds4Raw.cs`: "the two fingers occupy 32-39, a byte earlier
  than a real DualSense"; same file: sticks 1-4, buttons 8-10, gyro 16-21, accel 22-27, timestamp 28-31. That matches
  our DualSense parser for the other fields.

**Omega touchpad presence:** the Omega has a physical touchpad (product page, reviews). The third-party bridge reads
two-finger tracking from the PS-mode report of PID 3A27. Our receiver (PID 3A29, 64-byte report 0x01, verified on
hardware for sticks, buttons and IMU) is the same product line. Its touch offset is not verified yet, so the quirk
row is marked `verified: false` until H21.

Parsing rules (`bridge-core::parse`):

- `PadState` gains `touch: [TouchPoint; 2]` (`TouchPoint { active: bool, id: u8, x: u16, y: u16 }`, Copy) and
  `touch_valid: bool`.
- DS4: use the last touch report of `min(num, max)`. `num == 0` means `touch_valid = false`: no new sample, the
  previous output is held.
- The touch base is a per-device quirk in `KNOWN_DEVICES`. The table becomes `(vid, pid) → DeviceInfo { format,
  touch: TouchLayout::{DualSense, DualSenseEarly, Ds4, None}, touch_verified }`. Unknown devices with
  `--format dualsense` use `DualSense`.
- Too-short reports: `touch_valid = false`; the rest parses as today.

### 6.2 Algorithm

Constants:

- `W = 1920` pad units per width (both pads; using one scale for both axes keeps diagonals undistorted)
- `V_REF = 1.5` pad widths per second (full deflection at sensitivity 1.0, linear curve, no deadzone)
- `DT_MIN = 0.5 ms`, `DT_MAX = 50 ms`, `REANCHOR = 100 ms`, `STALE = 100 ms`, `SNAP = 0.002`

Per pad report k, with time `t_k` in seconds:

- `t_k` is the pad sensor timestamp when present: the raw tick delta with wrap (`ts_wrap`) × `ts_unit`, added to
  the previous `t`.
- Otherwise it is the arrival time.

This avoids the Windows HID arrival jitter of about ±1 ms at 250 Hz (±25 % speed noise).

```
dt_raw = t_k - t_{k-1};   dt = clamp(dt_raw, DT_MIN, DT_MAX)

tracking:
  primary = the active point whose id equals the tracked id, else the first active point (new anchor)
  moving  = primary exists AND it was active with the same id in the previous sample AND dt_raw <= REANCHOR

smoothing:
  a = 1                              if smoothing_ms == 0
  a = 1 - exp(-dt / (smoothing_ms / 1000))   otherwise

if moving:
    v_raw = ((x_k - x_{k-1}) / W,  (y_k - y_{k-1}) / W) / dt          # pad widths per second
    v_s   = v_s + a * (v_raw - v_s)
elif primary exists (landing or new id):
    v_s = (0, 0)                                                     # anchor only: no jump on touch-down
else:
    v_s = (0, 0)                                                     # finger lifted

if primary exists:
    s   = |v_s|
    n   = s * sensitivity / V_REF
    m   = 0                                   if n <= deadzone
          min((n - deadzone) / (1 - deadzone), 1)   otherwise
    c   = curve(m)                            # [0,1] -> [0,1]
    mag = c * max_deflection
    out = (s > 0) ? mag * ( v_s.x / s,  -(v_s.y / s) * (invert_y ? -1 : 1) ) : (0, 0)   # stick up = +y
else:                                         # lifted: decay (return to center)
    out = (release_ms == 0) ? (0, 0) : out_prev * exp(-dt / (release_ms / 1000))
    if |out| < SNAP: out = (0, 0)

stale guard (in Converter::payload(now)): if now - t_last_update > STALE, out = (0, 0)
```

"Finger stops" needs no extra rule: the position stops changing, `v_raw = 0`, and `v_s` decays with the smoothing time
constant. "Finger lifts" uses `release_ms`. A large `release_ms` (300+ ms) gives a glide feel.

Curves (`m ∈ [0,1]`):

| Kind | Formula | Parameter | Range | Default |
|---|---|---|---|---|
| `linear` | `c = m` | — | — | |
| `power` | `c = m^γ` (`c = 0` at `m = 0`) | `exponent` γ | 0.2..=5.0 | **1.5 (default curve)** |
| `s_curve` | `c = m^k / (m^k + (1-m)^k)` (exact at 0, 0.5, 1) | `steepness` k | 1.0..=6.0 | 2.0 |
| `custom` | piecewise linear through the points | `points` | 2..=8 points, `x0 = 0`, `x_last = 1`, x strictly increasing, y in [0,1], y non-decreasing | `[[0,0],[1,1]]` |

Combination with the physical stick:

- `phys` = the normalised stick vector from the existing code (deadzone and unit-circle clamp of `stick_to_switch`,
  split into `stick_norm()` + `to12()` with the same arithmetic).
- `combine = "add"` (default): `v = phys + out`; if `|v| > 1` then `v /= |v|`.
- `combine = "max"`: `v = |out| > |phys| ? out : phys` (whole vectors, no axis mixing).
- The result goes through `to12()` into the head of the chosen stick. The other stick is untouched.

Touchpad click (`click`):

- `capture` (default, today's mapping)
- `stick` (press of the target stick: LStick 0x08 / RStick 0x04)
- `none`

In `default` mode nothing changes: Capture, no touch processing, byte-identical heads, so the frozen convert goldens
keep passing.

### 6.3 bridge-core integration

- New `bridge-core/src/touch.rs`:
  - `TouchCfg` (Copy: enums, f64 fields, `[(f32, f32); 8]` + `len` for custom points)
  - `TouchStick { tracked_id, last: Option<(t, x, y, active)>, v_s, out, t_last }`
  - `TouchStick::update(&mut self, t, &[TouchPoint; 2], valid, &TouchCfg) -> [f64; 2]`
  - `TouchStick::output(now) -> [f64; 2]` (stale guard)
  - `pub fn curve(&Curve, m) -> f64`
- No allocation, no I/O, no clock reads: time is an argument, so tests use a virtual clock.
- `ConvSettings` gains `touch: TouchCfg` (stays Copy, so `InputCtl::Conv` is unchanged).
- `Converter::update` runs touch before the repeat-report early return: a repeat carries no motion, so the update
  decays correctly. `build_head` combines it with the target stick. `payload(now)` applies the stale guard only when
  `mode == joystick` (it rebuilds the head only if the guard changed the output).
- The live frame (`state.rs` `LiveFrame`) gains:
  - `ps.touch: [[active, id, x, y]; 2]`;
  - `touch: Option<{ out: [f32; 2], m: f32, c: f32, speed: f32 }>` (the curve operating point), present in joystick
    mode only.
  - The triple buffer already carries `PadState` (Copy); the touch output is copied next to it.
- `tests/no_alloc.rs` gets `joystick_mode_does_not_allocate` (release build, custom curve, 10,000 reports).

### 6.4 Settings schema and validation

Under `mapping` (additive, `SETTINGS_VERSION` stays 1; older apps drop the unknown field with a warning):

```json
"touchpad": {
  "mode": "default",
  "stick": "right",
  "sensitivity": 1.0,
  "deadzone": 0.05,
  "max_deflection": 1.0,
  "smoothing_ms": 20,
  "release_ms": 40,
  "combine": "add",
  "invert_y": false,
  "click": "capture",
  "curve": { "kind": "power", "exponent": 1.5 }
}
```

| Field | Type | Range | Default |
|---|---|---|---|
| `mode` | `"default"` \| `"joystick"` | | `"default"` |
| `stick` | `"left"` \| `"right"` | | `"right"` |
| `sensitivity` | f64 | 0.1..=10.0 | 1.0 |
| `deadzone` | f64 | 0.0..=0.5 | 0.05 |
| `max_deflection` | f64 | 0.1..=1.0 | 1.0 |
| `smoothing_ms` | u16 | 0..=200 | 20 |
| `release_ms` | u16 | 0..=1000 | 40 |
| `combine` | `"add"` \| `"max"` | | `"add"` |
| `invert_y` | bool | | false |
| `click` | `"capture"` \| `"stick"` \| `"none"` | | `"capture"` |
| `curve` | tagged by `kind` (6.2 table) | | power 1.5 |

Why these defaults:

- Touch coordinates jitter by about ±2 units per report at rest, which is ±0.26 widths/s raw. A 20 ms EMA cuts that
  to about ±0.03 n, under the 0.05 deadzone.
- 1.5 widths/s for full deflection is a 0.65 s swipe across the pad.
- 40 ms release stops the camera at once but without a hard step.

Validation:

- **Strict** (`Settings::validate`): the first problem comes back as one sentence, for example `touchpad.curve: custom
  points must start at x=0 and end at x=1`, `touchpad.sensitivity must be 0.1..10, got 12`. Non-finite numbers are
  rejected.
- **Lenient** (`from_value_lenient`): a bad field falls back to its default with a warning. A bad `curve` falls back
  to the default curve. Unknown fields are dropped.
- **TypeScript:** `app/src/ui/settingsForm.ts` validators mirror these.

### 6.5 UI

- **Settings → new "Touchpad" card** under Mapping:
  - Mode (Segmented: "Capture button" | "Joystick").
  - When the mode is Joystick: Stick (Left | Right), Curve (Linear | Power | S-curve | Custom) with its parameter
    slider, the curve editor, sliders for sensitivity (log scale), deadzone, max deflection, smoothing and release
    (ms), Combine (Add | Max), Invert Y (toggle), Click (Capture | Stick press | None).
  - Every control writes through `editSetting("mapping.touchpad.<field>", v)`, the existing path.
- **Curve editor** (`components/CurveEditor.tsx`, canvas 240 × 240, pure math in `ui/touchCurve.ts`):
  - Draws the curve, the grid, the deadzone band (applied before the curve, shown on the input axis) and the
    max-deflection line.
  - The live operating point (m, c) comes from `LiveFrame.touch` at 30 Hz without React renders (the `useCanvas`
    pattern).
  - Custom points: drag; double-click adds a point (up to 8); Delete or right-click removes a point (never an
    endpoint); endpoints move in y only.
  - Keyboard: Tab focuses points; arrows move 0.01 (Shift 0.1); Enter adds a point after the focused one.
  - A numeric table of the points is the accessible fallback.
- **Live preview:**
  - The existing `StickPlot` of the target stick already shows "sent to the Switch". It adds a thin arrow for the
    touch contribution.
  - The Live controller card shows `TouchpadPlot` (an aspect-correct pad box with up to 2 finger dots and the velocity
    vector) when the mode is joystick.
- **Mock backend** (`mock.ts`) simulates a finger circle so `?mock` shows everything.
- **Consistency of curves:** a Rust test writes `app/src/ui/touch_curve.fixture.json` (curve kinds × 101 sample
  points) when run with `--ignored --exact write_curve_fixture`. `touchCurve.test.ts` checks the TS evaluation
  against it within 1e-9. A normal Rust test fails if the committed fixture differs from what Rust computes now.

### 6.6 Tests

- **parse:**
  - DualSense USB/BT touch decoding at the bit level (x 0..1919, y 0..1079, ids, inactive bit);
  - DS4 USB/BT with `num` = 0, 1, 3 and 5 (clamped);
  - the SCUF early layout;
  - short reports → `touch_valid = false`;
  - testkit `DsReport`/`Ds4Report` builders gain touch fields.
- **touch** (virtual clock):
  - landing gives no jump;
  - a constant swipe of 1.5 widths/s with the linear curve → |out| = 1.0 ± 1e-9 after settling;
  - deadzone boundary;
  - each curve at m = 0, 0.25, 0.5, 1 (power 2 → 0.0625/0.25; S-curve(2) at 0.25 → 0.1);
  - custom interpolation;
  - smoothing step response 63.2 % ± 1 % after one time constant;
  - release decay < 1 % after 5 time constants and a snap to 0;
  - second-finger handover (no jump);
  - an id change re-anchors;
  - a 100 ms gap re-anchors;
  - the stale guard;
  - combine add (clamped to the unit circle) and max;
  - invert_y;
  - DS4 `num = 0` holds;
  - pad timestamp wrap (u16 for DS4, u32 for DualSense).
- **convert:** joystick off → heads byte-identical to `default` (all goldens pass); joystick on → the other stick
  untouched; click modes.
- **settings:** strict and lenient for every field; a JSON round trip; the custom-points rules.
- **no_alloc:** 6.3.
- **front-end:** `touchCurve.test.ts`, `touchForm.test.ts` (validators), `panels.test.ts` (card renders in mock,
  values wire through), store round trip.

---

## 7. Part D: removing `pc/`

### 7.1 Freeze the goldens

1. Before deleting anything, run `python -I app/tools/golden/gen_*.py --check` once at the parent commit to show the
   committed JSON equals the Python output. Record the output in the PR.
2. `.gitattributes`: add `*.json text eol=lf` and `*.toml text eol=lf`. Renormalise.
3. Add `tests/golden_frozen.rs` to `procon-protocol` (dev-dependency `sha2`, already a workspace dependency) and to
   `bridge-core`. It holds a table of file → SHA-256 of the LF-normalised content and fails with "golden fixtures are
   frozen: never edit them; add a new fixture with a hand-checked expectation instead". Values on this checkout
   (informational; WP1 recomputes after renormalisation):

   | File | SHA-256 |
   |---|---|
   | `procon-protocol/tests/golden/protocol.json` | `480c096d19853167c44a9b7fbc4d5a1f1cc6ef12dd7cedffc53cfaaf2d55cd28` |
   | `bridge-core/tests/golden/convert.json` | `ac468029a3b1aeae71e5f0e3dea3f7a656c5704e88549c6b1e4b4d9ac66da0a8` |
   | `bridge-core/tests/golden/imu.json` | `148de242efd71fee864aed6db48c9f095ed537ac27995323bc97fbf359a47b16` |
   | `bridge-core/tests/golden/rumble.json` | `37728ae835d0c736bdb19397e75cec682dca50c607917504df2b9c10b14c289e` |
   | `bridge-core/tests/golden/stats.json` | `5d76a98563dc1491f358e63ba461dc5b3854fd22d5f3e5bad8721dd12e377922` |

4. `tests/golden/README.md` in each crate states the provenance: generated by `app/tools/golden/gen_*.py` from the
   Python reference at commit `8950b84`, frozen when `pc/` was removed, plus the rule above. The generator README's
   JSON rules (bit patterns, hex) move there.

### 7.2 Deletions and CI

- Delete `pc/` (sources, tests, README, `requirements.txt`, caches) and `app/tools/golden/` (generators,
  `golden_common.py`, README after its content moved).
- `ci.yml`:
  - remove the job `pc`;
  - remove the job `golden-drift`;
  - `lint`: drop "Check pc/" and "Check app/tools/golden", add `ruff check tools --select E9,F` (`bt_inquiry.py`,
    `check_md_links.py`).
- `.gitignore`: keep the Python rules (tools/ still has Python).

### 7.3 Tools (decided: D16)

- `tools/procon_input.py` becomes `app/crates/bridge-core/examples/procon_input.rs`:
  - The same flags: `--port --press --at --hold --count --period --pair --command HEX@S --reset --set --duration
    --quiet-stats`.
  - It uses `procon-protocol` and the `serialport` crate directly (DTR/RTS low; `--reset` pulses RTS), not the
    supervisor. It is a protocol-level test tool.
  - It adds `--dump-frames N` (prints the first N frames, no port): an offline check and the acceptance hook.
  - Delete the `.py`.
- `tools/bt_inquiry.py` stays: standard library only, Windows-only diagnostic, no `pc/` import. A Rust port would add
  `windows` Bluetooth features to the workspace for no user gain.

### 7.4 Docs and links

Update and remove every reference to `pc/`, `bridge.py`, `procon_input.py`, the Python test counts and the golden
generators:

- `README.md` (intro, status box, how-it-works box, "Reference command line" section → "Command line": the headless
  example and `procon_input`, docs table)
- `CONTRIBUTING.md` (layout, dev setup, the golden rule rewritten as "frozen fixtures", PR checklist, protocol rule now
  "firmware(s) + app")
- `docs/ARCHITECTURE.md` (components, data flow now `bridge-core` names, threads table PC row)
- `docs/LATENCY.md` (`--latency` → app Latency section / `headless --seconds N`)
- `docs/RELEASE.md` (CI job list)
- `docs/PROTOCOL.md` (first sentence)
- `firmware/README.md` (tool commands)
- `app/README.md` (golden section)
- `.github/ISSUE_TEMPLATE/bug_report.yml`, `.github/pull_request_template.md`
- `THIRD_PARTY.md` (drop Python deps)
- `docs/APP-DESIGN.md`: one note at the top ("`pc/` was removed in 0.4; mentions of it describe where the port came
  from"). The historical body stays.

`python -I tools/check_md_links.py` must pass.

### 7.5 Keeping the protocol tests meaningful without Python

- The frozen goldens still replay byte for byte (they came from a second implementation).
- New cross-direction tests in `procon-protocol`, possible now that both directions are Rust:
  - proptest `encode_* → EspParser` (the PC sends, the firmware parses);
  - proptest firmware-side `encode_frame` → `FrameDecoder` (the firmware sends, the PC decodes), with random garbage,
    split feeds, boot ROM text and bad CRCs injected;
  - every frame type round trip (STATS pack/parse, INFO encode/parse, PONG).
- The C-derived fixtures (3.12.2) keep a second implementation as oracle for the firmware rules.

---

## 8. CI matrix

| Job | Today | After WP1-WP13 (migration) | After WP14 (C removed) |
|---|---|---|---|
| `pc` (ubuntu, windows) | pytest | **removed** (WP1) | — |
| `lint` | ruff `pc/`, `app/tools/golden` | ruff `tools/` | same |
| `docs-links` | yes | yes | yes |
| `boards` | — | `procon-boards check` + `matrix` output (WP3) | same |
| `firmware-tests` (C Unity) | yes | yes | **removed** |
| `firmware-build` (C, PlatformIO) | artifact `esp32dev-firmware` | artifact `firmware-esp32-devkit-c` + `build.json` (WP8) | **removed** |
| `firmware-rs-build` (ubuntu, matrix = boards) | — | build normal + debug-log, images, size gate, partitions sha check vs C, artifacts `firmware-<id>`, `firmware-<id>-debug-log` (WP9) | same; partitions check vs the frozen hash |
| `app-version` | yes | yes | yes |
| `app-rust` (ubuntu, windows) | 3 crates | + `procon-fw-core`, `procon-boards`; `golden_frozen`; ubuntu adds `--features c-parity` and `thumbv7em-none-eabihf` no_std builds of `procon-protocol` and `procon-fw-core` | c-parity removed; frozen C fixtures stay |
| `golden-drift` | Python vs JSON | **removed** (WP1) | — |
| `app-frontend` | yes | yes | yes |
| `app-windows` | needs `firmware-build` | needs `firmware-build` (C bundled); the Rust images are checked by the separate job `app-stage-rust` (needs `firmware-build` and `firmware-rs-build`, `stage --impl rust` then `--check`), so a cold firmware-rs-build (about 30 min) never delays the installer build | needs `firmware-rs-build` (Rust bundled) |
| `release.yml` | C firmware + app | C firmware bundled; Rust artifacts not attached (decided: nothing Rust is released before parity) | Rust bundle, per-board zip |

The no_std proof needs `rustup target add thumbv7em-none-eabihf` in `app-rust` (ubuntu):
`cargo build --locked -p procon-protocol -p procon-fw-core --no-default-features --target thumbv7em-none-eabihf`.

---

## 9. Docs to write or update

| Doc | WP | Content |
|---|---|---|
| `docs/V2-DESIGN.md` | this | This design |
| `docs/BOARDS.md` | WP3 | 5.9 |
| `boards/_template/board.toml` | WP3 | Commented template |
| `docs/PROTOCOL.md` | WP2 | 4.5 |
| `app/crates/*/tests/golden/README.md` | WP1 | 7.1 |
| `app/crates/procon-fw-core/UNITY_MAP.md` | WP5, WP10 | 3.12.1 |
| `firmware-rs/README.md` | WP9 (build), WP13 (behaviour) | Toolchain install (espup command and pinned versions), build, images, flash, debug build, Windows notes; behaviour links to the inventory |
| `docs/PARITY.md` | WP15, WP16 | Checklist 3.12.4 with C baseline and Rust results, pasted STATS and summaries |
| `app/README.md` | WP1, WP7, WP11 | Golden section; touchpad mode; board detection |
| `README.md`, `CONTRIBUTING.md`, `docs/ARCHITECTURE.md`, `docs/RELEASE.md`, `docs/LATENCY.md` | WP1 (pc), WP14 (Rust firmware, PlatformIO removal) | 7.4; WP14: "Firmware (Rust)" dev setup, layout, where-to-change table, CI jobs, release steps |
| `firmware/README.md` | WP14 | The Rust `firmware-rs/README.md` becomes it; the long behaviour sections (pairing, sleep, stuck link, sniff, STATS, congestion, known limitations) are kept, with file names updated |
| `THIRD_PARTY.md` | WP1, WP9, WP4 | Remove Python rows; add esp-idf-sys/hal/svc, embuild, ldproxy, espup (MIT OR Apache-2.0), critical-section, toml, cc; Linux `hid-playstation.c` (GPL-2.0, facts only) and pedjaaaaa/Scuf-Omega-PS5-for-PC (MIT, facts only) |
| `CHANGELOG.md` | orchestrator | Each WP report includes its entry text; the orchestrator merges them (no parallel edits) |

---

## 10. Risks and mitigations

| # | Risk | Likelihood / impact | Mitigation |
|---|---|---|---|
| K1 | **esp-idf-svc has no BT Classic HID wrapper** | Certain / medium | Use esp-idf-sys raw bindings (they include `esp_hidd_api.h`, `esp_sdp_api.h`); only `fw::bt::bluedroid::ffi` touches them; no dependency on svc's `BtDriver` bring-up order (which would not allow the base-MAC, BLE-release, sleep-disable and TX-power order of F45/F46) |
| K2 | **Bluedroid callbacks from Rust** (stack overflow on BTC, panics across FFI, blocking) | Medium / high | 3.4: copy-out events, no alloc, `panic = "abort"`, BTC stack 6144, high-water logging (H17), mutex rules from C kept |
| K3 | **Private struct layouts** in the shim move with IDF | Low (pinned 5.5.3) / high | C shim compiled against the exact headers (D3); IDF upgrades are separate hardware-tested changes; WP9 builds the shim with `-Werror` |
| K4 | **Binary size** | Low / medium | Budget 3.10, CI size gate, `opt-level = "s"`, fat LTO, svc with minimal features |
| K5 | **NVS / pairing compatibility** | Low / high | 3.8; H02 and H23 are must-pass; rollback image bundled until WP14 |
| K6 | **Timing differences** (Rust code; the single global critical section: esp-idf-hal's is a global FreeRTOS recursive mutex and it did show up in the wait figures on hardware, about 100 us per report, WP16) | Medium / medium (happened, fixed) | Fixed: the firmware uses an IDF spinlock critical section (`src/platform/espidf/critical.rs` of the firmware crate, the C firmware's `portENTER_CRITICAL`; `esp-idf-hal` without its `critical-section` feature), H06 wait 0.136 ms against 0.132 on C. Sim S03, differential tests, H06/H16 against the same-session C baseline; `opt-level = 3` per package was tried and not kept |
| K7 | **Bootloader / image header mismatch** (espflash `save-image` vs IDF) | Low / high | 3.5.6 header-byte and partition sha checks; H01 |
| K8 | **esp toolchain / esp-idf-sys build fragility on Windows** | High on Windows / low | Build in CI and WSL; documented short target dir |
| K9 | **The hardware session is long** (~3 h) and needs the user | Certain / medium | One session, ordered checklist, debug and normal images pre-built as artifacts, WP14 branch ready |
| K10 | **SCUF touch offset** for 3A29 differs from both known layouts | Medium / low | H21 with the raw report view; the quirk table is one row |
| K11 | **Removing `pc/` loses the oracle** for future behaviour changes | Certain / medium | Frozen fixtures plus a rule: a deliberate change adds a new fixture with a hand-derived expectation; cross-direction proptests |
| K12 | **App grows per board** (images embedded) | Low now / low | About 0.6-1 MB per board; reconsider downloads when there are more than 3 boards |
| K13 | **Licensing**: GPL-3.0 project code linked with Apache-2.0 IDF/Bluedroid (compatible with GPLv3) and Espressif's closed BT controller library `libbtdm_app.a` (unchanged from the C firmware, a pre-existing question). Rust crates are MIT/Apache | Existing / legal | No change introduced by V2; list the new crates in THIRD_PARTY.md; flag the controller blob question to the maintainer (12) |
| K14 | **Double-maintenance window** (C and Rust) | Certain / medium | Freeze C changes to INFO only (WP6) and to fixes that a hardware test demands; parity work keeps one source of truth (the C behaviour) via the fixtures |
| K15 | **A pthread `std::sync::Mutex` shared with the BTC task** | Low / medium | FreeRTOS mutexes have priority inheritance; never held across stack calls (rule 5) |

---

## 11. Work packages

Rules for every WP:

- One dev session each (target < 200k tokens). Work in its own worktree.
- Do not commit unless the orchestrator says so.
- Touch only the files listed under "Owns". Shared files (`ci.yml`, `app/Cargo.toml`, `CHANGELOG.md`) change only in the
  blocks named.
- Every WP ends green on:

  ```
  cd app
  cargo fmt --all --check
  cargo clippy --locked -p procon-protocol -p bridge-core -p firmware-flash --all-targets -- -D warnings
  cargo test --locked -p procon-protocol -p bridge-core -p firmware-flash
  ```

  Add the new crates to these commands once they exist. Add `npm run typecheck && npm test && npm run build` when
  `app/src` is touched. Add `python -I tools/check_md_links.py` when docs are touched.
- Each WP report contains: files changed, decisions, check output, CHANGELOG entry text, what is left.

Hardware column: **HW** = needs the ESP32 on COM3 plus the Switch 2 (and the Omega). Every HW WP is in the final
session.

### 11.1 Order and parallelism

| Wave | WPs (parallel within a wave) | Needs |
|---|---|---|
| 1 | WP1 pc-removal · WP2 protocol-core · WP3 boards-registry · WP4 touchpad-core | — |
| 2 | WP5 fw-core-A · WP6 c-info · WP7 touchpad-ui · WP8 flash-multiboard · WP9 firmware-rs-skeleton | WP5: WP2 · WP6: WP2 · WP7: WP4 · WP8: WP2, WP3 · WP9: WP2, WP3 |
| 3 | WP10 fw-core-pace · WP11 app-board-detect | WP10: WP5 · WP11: WP6, WP8 |
| 4 | WP12 fw-core-bridge | WP10 |
| 5 | WP13 firmware-rs-bluedroid | WP9, WP12 |
| 6 | WP14 c-removal (branch, **not merged** until WP16 passes) | WP13, WP11 |
| HW session | WP15 HW-A (app + C baseline) → WP16 HW-B (Rust parity, then merge WP14, then smoke) | WP6, WP7, WP11 merged; WP13, WP14 ready |

**Protocol PR rule (C1):** WP2 (spec and crate), WP6 (C firmware) and WP11 (app) merge to `main` together as one PR.
WP9 and WP13 implement INFO in Rust from the start.

### 11.2 Packages

#### WP1 pc-removal (wave 1, no HW)

- **Goal:** sections 7.1-7.5.
- **Owns:**
  - delete `pc/**`, `app/tools/golden/**`, `tools/procon_input.py`
  - new `app/crates/procon-protocol/tests/golden_frozen.rs`, `app/crates/bridge-core/tests/golden_frozen.rs`, both
    `tests/golden/README.md`
  - new `app/crates/bridge-core/examples/procon_input.rs`
  - `sha2` dev-dependency lines in the two crates' `Cargo.toml`
  - `.gitattributes`
  - `ci.yml` jobs `pc`, `lint`, `golden-drift` only
  - the docs in 7.4
  - `THIRD_PARTY.md` Python rows
- **Acceptance:**
  - `git ls-files pc app/tools/golden tools/procon_input.py` → empty output.
  - `cd app && cargo test --locked -p procon-protocol -p bridge-core` → `test result: ok` for every target, including
    `golden_frozen`.
  - Edit one byte of `convert.json` locally → `cargo test -p bridge-core --test golden_frozen` fails with the "frozen"
    message. Revert.
  - `cargo run -p bridge-core --example procon_input -- --dump-frames 1` prints one line that starts with
    `a5 5a 10 2d 00 00 00 00 08 80 00 08 80 50 fd 00 00 c6 0f` and ends with a CRC byte. The example self-checks it
    with `FrameDecoder` and exits 0.
  - `cargo run -p bridge-core --example procon_input -- --help` lists all 11 flags of 7.3 plus `--dump-frames`.
  - `ruff check tools --select E9,F` → `All checks passed!`
  - `git grep -nE "pc/|bridge\.py|procon_input\.py|golden-drift|pytest" -- . ":!CHANGELOG.md" ":!docs/V2-DESIGN.md" ":!docs/APP-DESIGN.md"`
    → no output.
  - `python -I tools/check_md_links.py` → exit 0.

#### WP2 protocol-core (wave 1, no HW)

- **Goal:**
  - `procon-protocol` `no_std` + `std` default feature;
  - `esp_parser` (port of `frame_parser.c` + its 18 Unity tests);
  - `Stats::to_bytes` (saturating; shared with the firmware);
  - INFO + COMMAND 0x03 constants, `encode_info` / `parse_info`;
  - cross-direction proptests (7.5);
  - PROTOCOL.md (4.5).
- **Owns:** `app/crates/procon-protocol/**`, `docs/PROTOCOL.md`.
- **Acceptance:**
  - `cargo test --locked -p procon-protocol` → ok; `cargo test -p procon-protocol -- --list` shows the 18
    `esp_parser::tests::*` names matching `test_frame_parser.c`.
  - `cargo test -p procon-protocol info` → the two frames of 4.4 encode byte-exact and parse back.
  - `rustup target add thumbv7em-none-eabihf; cargo build --locked -p procon-protocol --no-default-features --target thumbv7em-none-eabihf`
    → `Finished`.
  - `cargo test --locked -p bridge-core` → still ok (the app is unchanged).
  - The PROTOCOL.md diff contains the INFO table and the COMMAND row.

#### WP3 boards-registry (wave 1, no HW)

- **Goal:** sections 5.2, 5.3, 5.9.
- **Owns:**
  - `boards/**` (`esp32-devkit`, `_template`)
  - `app/crates/procon-boards/**`
  - `docs/BOARDS.md`
  - `app/Cargo.toml` (`procon-boards` and `toml = "1.2.3"` in `[workspace.dependencies]`)
  - `ci.yml` new job `boards` (appended)
- **Acceptance:**
  - `cd app && cargo run --locked -p procon-boards --example boards -- check ../boards` → `ok: 1 board (esp32-devkit), 1 template`.
  - `... -- matrix ../boards` → `{"include":[{"board":"esp32-devkit","features":""}]}`.
  - `cargo test -p procon-boards` → ok, including one rejection test per rule 1-10 with its sentence, and
    `partitions_equal_firmware_csv`.
  - Every chip message of 5.3 has a test.
  - `python -I tools/check_md_links.py` → exit 0.

#### WP4 touchpad-core (wave 1, no HW)

- **Goal:** sections 6.1-6.4 and 6.6 (Rust part).
- **Owns:**
  - `bridge-core/src/{parse.rs, touch.rs (new), convert.rs, settings.rs, lib.rs (mod line)}`
  - `testkit/reports.rs`
  - `tests/no_alloc.rs`
  - new `tests/touch.rs`
  - `app/src/ui/touch_curve.fixture.json` (generated)
- **Acceptance:**
  - `cargo test --locked -p bridge-core` → ok, golden tests unchanged and passing.
  - `cargo test -p bridge-core touch` lists at least the tests named in 6.6 and passes.
  - `cargo test --locked -p bridge-core --release --test no_alloc` → ok, including `joystick_mode_does_not_allocate`.
  - `cargo test -p bridge-core settings` → strict and lenient cases pass.
  - The fixture check test passes.

#### WP5 fw-core-A (wave 2, no HW)

- **Goal:**
  - create `procon-fw-core` (`no_std`, `forbid(unsafe)` except the test FFI);
  - `time`, `tunables`, `rtcfg` (9), `spi_image` + `report` (40), `stats` + `TxQueue` (13), `watch` (10), `identity`
    (descriptor, SDP strings, bd-addr policy), `log::LineBuf`, `info` packing;
  - the `c-parity` harness and `freeze-c` for these modules;
  - `UNITY_MAP.md` (part).
- **Owns:** `app/crates/procon-fw-core/**` (except `pace.rs` and `bridge/`), `app/Cargo.toml` workspace dependency
  line.
- **Acceptance:**
  - `cargo test --locked -p procon-fw-core` → 72 ported tests plus the new ones pass.
  - `cargo test --locked -p procon-fw-core --features c-parity` (Linux) → ok; each property runs ≥ 10,000 cases (the
    proptest config is asserted in the test file).
  - `cargo test -p procon-fw-core --test c_frozen` → ok, without a C compiler.
  - `cargo build -p procon-fw-core --no-default-features --target thumbv7em-none-eabihf` → `Finished`.

#### WP6 c-info (wave 2, no HW)

- **Goal:** the C firmware implements INFO (4.2) and COMMAND 0x03.
- **Owns:**
  - new `firmware/src/info.[ch]` (pure packing)
  - new `firmware/test/test_info/test_info.c`
  - in `firmware/src/`: `protocol.h` (constants), `link.c/h` (`link_send_info`), `bt_hid.c` (command case 0x03 only),
    `main.c` (`FW_VERSION "0.3.0"`, INFO after the neutral RUMBLE)
  - `platformio.ini` native filter (`+<info.c>`)
  - `firmware/README.md` (one row in the behaviour table)
- **Acceptance:**
  - `cd firmware && pio test -e native` → all 137 old cases plus the new INFO cases succeed; the C INFO bytes equal
    the C frame of 4.4.
  - `pio run -e esp32dev` → success; `firmware.bin` ≤ 1,572,864 B.
  - `git diff --stat firmware/src/bt_hid.c` → only the command switch lines changed.

#### WP7 touchpad-ui (wave 2, no HW)

- **Goal:** section 6.5, plus the live-frame fields from 6.3 in `state.rs` and `src-tauri` serialisation if needed.
- **Owns:**
  - `app/src/components/{CurveEditor.tsx, TouchpadCard.tsx, TouchpadPlot.tsx (new), StickPlot.tsx, LiveView.tsx, SettingsPanel.tsx}`
  - `app/src/ui/{touchCurve.ts, touchForm.ts (new), settingsForm.ts}` and tests
  - `app/src/{api.ts, mock.ts, store.ts}` touch parts
  - `bridge-core/src/state.rs` `LiveFrame` touch fields
  - `app/README.md` touchpad section
- **Acceptance:**
  - `cd app && npm run typecheck && npm test && npm run build` → all pass; the new tests are listed.
  - `cargo test --locked -p bridge-core` → ok (LiveFrame serialisation test includes the touch fields).
  - In `npm run dev` + `?mock`: Settings → Touchpad shows the card; switching to Joystick shows the editor with a
    moving operating point. Covered by `panels.test.ts`, no manual step required.

#### WP8 flash-multiboard (wave 2, no HW)

- **Goal:**
  - manifest schema 2 with schema 1 read (5.5);
  - per-board layout from `procon-boards`;
  - `Target::device_info` and board checks (5.7);
  - `detect(port) -> DeviceFacts`;
  - the `stage` example replaces `stage-firmware.ps1`;
  - manifest-driven `src-tauri/build.rs` and `firmware_bundle.rs`;
  - the C `firmware-build` job writes `build.json` and the new artifact name;
  - `app-windows` and `release.yml` stage with the example.
- **Owns:**
  - `app/crates/firmware-flash/**`
  - `app/src-tauri/{build.rs, src/firmware_bundle.rs}`
  - delete `app/scripts/stage-firmware.ps1`
  - `ci.yml` jobs `firmware-build` (C, step lines) and `app-windows`
  - `.github/workflows/release.yml`
  - `docs/RELEASE.md` staging section
- **Acceptance:**
  - `cargo test --locked -p firmware-flash` → ok, including: v1 and v2 manifest parse; a v2 segment over `nvs`
    rejected; layout per board equals the old constants for `esp32-devkit`; detection classification for fake
    `DeviceInfo` of esp32 / esp32s3 / esp32c3 / esp32 single-core / esp32 no-BT with the 5.3 messages; a wrong chip
    refused before any write (fake `Target` records no calls).
  - `cargo run -p firmware-flash --example stage -- --from <dir with firmware-esp32-devkit-c> --to <tmp>` → writes
    `manifest.json` (schema 2) and `esp32-devkit/*.bin`; `--check` on it → `bundle ok: 1 board`.
  - `cargo run -p firmware-flash --example flash_cli -- --dry-run --board esp32-devkit --dir <tmp>` prints the plan with
    offsets 0x1000/0x8000/0x10000 and "nvs kept".
  - `app-windows` on CI green (staging through the example).

#### WP9 firmware-rs-skeleton (wave 2, no HW)

- **Goal:** sections 3.2, 3.3, 3.5 complete:
  - the crate, toolchain files, `build.rs` (board consts, tunable overrides), sdkconfig files;
  - the C shim component (bt_btc.c port, header, bindings);
  - a minimal `main.rs`: NVS, UART link task on core 1 (F09-F16 with the real `EspParser`), neutral RUMBLE, INFO,
    boot LOG lines, STATUS idle every second, PING/PONG, CONFIG stored via `core::settings`;
  - `scripts/images.sh`;
  - CI job `firmware-rs-build` with cache, size gate and sha/header checks;
  - `firmware-rs/README.md` (build part).
- **Owns:** `firmware-rs/**`, `ci.yml` new job `firmware-rs-build`, `THIRD_PARTY.md` esp-rs rows.
- **Acceptance:**
  - CI `firmware-rs-build` green; the artifact contains `bootloader.bin`, `partitions.bin`, `firmware.bin`,
    `build.json`.
  - The job log shows `partitions.bin sha256 a11982a2601a607baadac94c0f21fdb7fdbf910249ed5ba58af40be62c2ee98a`,
    `header 02-03 equal to C`, `firmware.bin <N> bytes (limit 1572864)`.
  - `cargo clippy --release -- -D warnings` (in the job) → clean.
  - `rg -n "unsafe" firmware-rs/src` → only `platform/espidf/*` and `bt/bluedroid/ffi.rs`.
  - Locally (WSL or CI): `PROCON_CFG_MIN_GAP_MS=30 cargo build --release` → the generated `tunables.rs` has 30;
    `PROCON_BOGUS=1` → the build fails naming it.

#### WP10 fw-core-pace (wave 3, no HW)

- **Goal:** `pace` (47 Unity tests including the alignment simulation), its differential tests and frozen fixtures,
  `UNITY_MAP.md` complete, and the test `unity_map_complete`.
- **Owns:** `app/crates/procon-fw-core/src/pace.rs`, its tests, the `UNITY_MAP.md` pace rows,
  `tests/golden/c_parity_pace.json`.
- **Acceptance:**
  - `cargo test --locked -p procon-fw-core` → ok; `-- --list | grep -c "pace::tests"` ≥ 47.
  - `cargo test -p procon-fw-core unity_map_complete` → ok (137 of 137 mapped).
  - The simulation tests reproduce the documented numbers: average carried age about 0.35 ms (±0.05) with ±200 µs
    jitter, about 0.75 ms with ±400 µs, minimum interval = the gap, about 229 reports/s at gap 4 ms over 4 ms input
    (C asserts the same).
  - `--features c-parity` → ok.

#### WP11 app-board-detect (wave 3, no HW)

- **Goal:**
  - section 5.6, 5.7 app side: request and parse INFO; legacy fallback; version after flash;
  - `FlashRunner::detect`;
  - `Settings.devices.board`;
  - port candidates from the registry;
  - state and API fields;
  - FirmwarePanel Board card, messages, override; EspCard shows implementation and board;
  - mock support.
- **Owns:**
  - `bridge-core/src/{supervisor.rs, rx.rs, state.rs (board/info fields), discovery.rs, settings.rs (devices.board only), testkit/fake_serial.rs}`
  - `bridge-core/tests/supervisor.rs`
  - `app/src-tauri/src/{commands.rs, state.rs}`
  - `app/src/{api.ts, store.ts, mock.ts}` board parts, `components/{FirmwarePanel.tsx, EspCard.tsx}`, `ui/flash.ts`
    and tests
- **Acceptance:**
  - `cargo test --locked -p bridge-core --test supervisor` → ok, with new tests:
    - `info_frame_sets_board_version_and_impl`
    - `legacy_firmware_without_info_assumes_esp32_devkit`
    - `version_is_known_after_flash_without_a_boot_line`
    - `unknown_command_reply_of_legacy_firmware_is_not_shown`
    - `detect_reports_unsupported_chip_message`
  - `npm test` → ok; `flash.test.ts` covers the board source text and disabled flash for an unsupported chip.
  - `cargo clippy --locked --workspace --all-targets -- -D warnings` on Windows CI (`app-windows`) → green.

#### WP12 fw-core-bridge (wave 4, no HW)

- **Goal:**
  - `hal` traits (5.8);
  - `core::bridge` with all components porting `bt_hid.c` logic (F17-F81 except platform glue);
  - `testkit` fakes;
  - the simulation scenarios S01-S15 (3.12.3);
  - inventory cross-reference table in the crate docs (`bridge/README.md`: F-id → function).
- **Owns:** `app/crates/procon-fw-core/src/{hal.rs, bridge/**, testkit/**}`, `tests/sim.rs`.
- **Acceptance:**
  - `cargo test --locked -p procon-fw-core --features testkit --test sim` → 15 scenario groups pass with the exact
    expectations of 3.12.3.
  - `cargo test --locked -p procon-fw-core` → everything still green.
  - `bridge/README.md` lists every F-id of section 2 that belongs to the core, each with a function and a test name
    (a test checks that every F-id string F17..F81 appears in it, except the platform-only ids listed there).
  - no_std build for `thumbv7em-none-eabihf` → `Finished`.

#### WP13 firmware-rs-bluedroid (wave 5, no HW)

- **Goal:**
  - the platform half: `bt/bluedroid` (start sequence F45-F49, hidd/gap/sdp callbacks → `Bridge`, `HidDevice` +
    `StackQuirks` via the shim);
  - tasks send/mgr/status with priorities, cores and stacks (3.6);
  - `esp_timer`; NVS store; settings persistence;
  - panic hook (LOG `panic: <file>:<line>` with try-lock, then abort);
  - debug-log feature (shim hook + drain, trace toggling, debug commands, `DEBUG_HOST`, counting allocator, stack
    high-water LOG);
  - `firmware-rs/README.md` behaviour part (links to section 2).
- **Owns:** `firmware-rs/src/**`, `firmware-rs/components/procon_bt_shim/**` (only if a new shim call is needed:
  justify).
- **Acceptance:**
  - CI `firmware-rs-build` green for the normal and debug-log builds, size within budget.
  - A review table in the WP report maps every F-id to `file:line` in `firmware-rs` or `procon-fw-core` (no gaps).
  - `rg -n "Box::new|Vec::|String::|format!" firmware-rs/src/{link,send}.rs firmware-rs/src/bt/bluedroid/hidd.rs`
    → no hits.
  - `rg -n "uart_driver_install|UartDriver::new" firmware-rs/src` → only inside the RX thread body.

#### WP14 c-removal (wave 6, branch only; merge after WP16 passes)

- **Goal:**
  - delete `firmware/` (C);
  - `git mv firmware-rs firmware`;
  - CI: remove `firmware-tests`, `firmware-build`, the c-parity feature run and the `cc` dependency (keep the
    frozen C fixtures and `tests/unity_tests.txt`);
  - `app-windows` and release bundle the Rust images;
  - `layout_matches_firmware_partitions_csv` reads `boards/esp32-devkit/partitions.csv`;
  - `.gitignore` PlatformIO lines removed;
  - docs 9 (WP14 rows).
- **Owns:** `firmware/**`, `firmware-rs/**` (move), `ci.yml`, `release.yml`, `.gitignore`, and the docs listed in 9 for
  WP14.
- **Acceptance (on the branch):**
  - `git ls-files firmware/src/bt_hid.c firmware/platformio.ini` → empty; `firmware/Cargo.toml` exists.
  - CI green on the branch, with no PlatformIO step: `git grep -nE "platformio|pio (run|test)" -- . ":!CHANGELOG.md" ":!docs/V2-DESIGN.md" ":!docs/PARITY.md"`
    → no output.
  - `cargo test --locked -p procon-fw-core` → ok without `c-parity`; `c_frozen` passes.
  - The `app-windows` artifact's `manifest.json` says `"impl": "rust"`, `"version": "0.4.0"`.

#### WP15 HW-A: app on real hardware, C baseline, touch offsets (HW session, part 1)

- **Needs:** WP6, WP7, WP11 merged; the user frees COM3; the Switch 2 and the Omega are at hand.
- **Steps:**
  1. Install the CI app build.
  2. Detect board (H22, first half).
  3. Flash C 0.3.0 without erase: INFO shown, version shown without a reboot.
  4. Run H01-H17, H19 and H20 on C (debug C image for H09, H10, H20) and record the numbers in `docs/PARITY.md`
     (C column).
  5. H21: raw report while dragging one, then two fingers. Set the 3A29 quirk and `touch_verified`.
  6. Touchpad joystick mode in a game (right stick camera): defaults usable; note any default change proposed.
- **Owns:** `docs/PARITY.md` (new), `bridge-core/src/parse.rs` (the quirk row only).
- **Acceptance:**
  - `docs/PARITY.md` C column filled for every listed item, with the pasted app Latency summary and three STATS
    lines per item.
  - H21 result recorded with byte offsets; `cargo test -p bridge-core parse` → ok after the quirk change.

#### WP16 HW-B: Rust parity, merge, smoke (HW session, part 2)

- **Needs:** WP13 artifact (normal and debug-log), WP15 done, WP14 branch ready.
- **Steps:**
  1. Flash Rust over C without erase.
  2. Run H01-H23 in order. A failing must-item stops the run: record logs, open a fix brief (C stays shipped), and
     re-flash C (H23 doubles as recovery).
  3. All must-items pass → the orchestrator merges WP14.
  4. H24 with the merged CI bundle.
- **Owns:** `docs/PARITY.md` (Rust column, verdict).
- **Acceptance:**
  - `docs/PARITY.md` Rust column filled.
  - Every must-item "pass".
  - H06 and H16 numbers equal to or better than C (±10 %).
  - H24 pass with the merged bundle.
  - Verdict line `Parity: PASS (date, firmware 0.4.0 <sha>)`.

### 11.3 Ownership conflicts and how they are avoided

- `ci.yml`: WP1 (jobs pc/lint/golden-drift), WP3 (adds `boards`), WP8 (`firmware-build` step lines, `app-windows`),
  WP9 (adds `firmware-rs-build`), WP14 (removals). Distinct blocks; the orchestrator merges in wave order.
- `bridge-core/src/settings.rs`: WP4 (`mapping.touchpad`, wave 1) before WP11 (`devices.board`, wave 3).
- `bridge-core/src/state.rs`: WP7 (live touch fields, wave 2) before WP11 (board fields, wave 3).
- `app/src/api.ts`, `store.ts`, `mock.ts`: WP7 then WP11 (sequential waves).
- `app/Cargo.toml` `[workspace.dependencies]`: WP3 and WP5 each add one line (different keys).
- `THIRD_PARTY.md`: WP1 (removes Python rows), WP9 (adds esp-rs), WP4 (adds the touch references) → rows in different
  tables; WP4 and WP1 are both wave 1, so WP4 puts its two rows in its report and the orchestrator applies them.
- `CHANGELOG.md`: orchestrator only.

---

## 12. Questions for the user and session prerequisites

No design question blocks the work: every choice above has a decision.

The hardware session needs the user:

1. **One sitting of about 3 hours** with COM3 free (the app closed by the agent, then reopened as the test app), the
   Switch 2 on the Change Grip/Order screen when asked, and the Omega receiver.
2. **Permission to re-pair the Switch 2** (forget + Change Grip/Order) during H04 and H12. H02 checks that no
   re-pairing is needed when moving from C to Rust.
3. **Permission to run a game or the controller test screen** for H14 (gyro) and for the touchpad check in WP15.

To raise with the maintainer, not blocking: the project is GPL-3.0 and every firmware build links Espressif's closed
Bluetooth controller library (`libbtdm_app.a`). This is unchanged by V2 and also true of the shipped C firmware. A
sentence in THIRD_PARTY.md about it would make the situation explicit.

---

## Appendix A. Firmware constants carried over (from `config.h`)

| Constant | Value | Rust (`core::tunables`) |
|---|---|---|
| `PROCON_CFG_MIN_GAP_MS` / `SEND_MODE` / `GYRO_MODE` / `ALLOW_SNIFF` | 6 / 1 / 2 / 0 (`ALLOW_SNIFF` is 2 = auto since 0.5.1, see `docs/PROTOCOL.md`) | `cfg_defaults` |
| `PROCON_IMU_REPORT_MS`, `PROCON_IMU_ELAPSED_MAX_MS`, `PROCON_IMU_NEWEST_FIRST` | 15, 100, 1 | `imu_*` |
| `PROCON_HANDSHAKE_INTERVAL_MS`, `PROCON_FIRST_REPORT_DELAY_MS`, `PROCON_HANDSHAKE_MAX_MS` | 66, 100, 2000 | `handshake_*` |
| `PROCON_SEND_BACKOFF_MS`, `PROCON_SNIFF_PAUSE_MS`, `PROCON_KEEPALIVE_MS` | 45, 250, 15 | |
| `PROCON_GAP_MAX_MS`, `PROCON_GAP_BACKOFF_WINDOW_MS`, `PROCON_GAP_RECOVER_MS` | 100, 200, 400 | |
| `PROCON_ALIGN_TO_ARRIVAL`, `_MIN_AGE_US`, `_MAX_DEFER_US`, `PROCON_ALIGN_SETTLE_US` | 1, 600, 3500, 300 | |
| `PROCON_WATCH_REPAIR_MS`, `_DISCONNECT_MS`, `_RESTART_MS`, `LINK_WATCH_MIN_REPORTS`, strikes | 1500, 2500, 4500, 10, 2 | |
| `PROCON_UART_BAUD`, TX/RX pins, `RX_FULL_THRESH`, `RX_TIMEOUT_SYMBOLS` | 921600, 1/3, 16, 2 | board + `uart_*` |
| `PROCON_SEND_TASK_PRIO`, `PROCON_RX_TASK_PRIO`, mgr, status, core | 8, 6, 4, 3, 1 | `task_*` |
| `PROCON_BT_TX_POWER_MIN/MAX` | N0 / P9 | `tx_power_*` |
| `PROCON_LINK_POLICY_DEFAULT` (`NO_SNIFF` unused) | 0x000F (0x0001) | |
| `PROCON_OUI`, CoD service/major/minor, VID/PID, device name | 7C:BB:8A, 0x001/5/2, 057E/2009, "Pro Controller" | `identity` |
| `PROCON_BATTERY_BYTE`, `VIBRATOR_BYTE`, `SPI_SERIAL`, colours, stick centre/delta | 0x90, 0xB0, 1, 323232/FFFFFF, 0x800/0x700 | `identity`, `spi_image` |
| bt_hid.c locals: `SUBCOMMAND_LOG_LIMIT`, `CONNECT_STUCK_MS`, `BUSY_FAILS_BEFORE_RESTART`, `FORGET_TIMEOUT_MS`, `SNIFF_ENFORCE_MS`, `WAKE_GIVEUP_MS` | 40, 12000, 5, 3000, 400, 30000 | `mgr_*` |
| link.c locals: RX/TX ring, LOG max, bad-frame report period, init timeout | 2048/1024, 120, 5000 ms, 2000 ms | `link_*` |
| `PROTO_INPUT_TIMEOUT_MS`, frame stall | 100, 50 | `proto` constants |
