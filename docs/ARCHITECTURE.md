# Architecture

How the pieces fit, where time goes, and where to change what. For the byte-level contract see
[PROTOCOL.md](PROTOCOL.md); for behaviour details see [CONTROLLERS.md](CONTROLLERS.md) (PC side) and
[firmware/README.md](../firmware/README.md); for the boards the firmware is built for see
[BOARDS.md](BOARDS.md). Back to the [project README](../README.md).

> Status: experimental. Timing figures marked *computed* follow from the design (baud rate, frame
> size, configured gap); figures marked *measured* come from a run on a PC without an ESP32. Nothing
> in this document has been measured on a real Switch 2 yet.

## Components

| Component | Where | Language | Job |
|---|---|---|---|
| Desktop app | `app/` | Rust (Tauri 2), TypeScript (React) | The PC side: Rust threads (HID read, convert, INPUT frames over an overlapped COM port), plus pairing, settings, live controller view, latency graphs, firmware flashing, tray and autostart. Its core, `bridge-core`, also runs without a window as the `headless` example. See "Desktop app" below and [APP-DESIGN.md](APP-DESIGN.md) |
| ESP32 firmware | `firmware/`, logic in `app/crates/procon-fw-core` | Rust, ESP-IDF 5.5.3 via esp-idf-sys, a small C shim | Pair with the Switch over Bluetooth Classic as a Pro Controller, answer its handshake, send 0x30 input reports built from the INPUT frames, report state and statistics back. Espressif's C Bluedroid stack does the Bluetooth; the shim reaches its private structs. It replaced the C firmware (up to 0.3.0) in 0.4.0. See [firmware/README.md](../firmware/README.md) |
| Serial contract | `docs/PROTOCOL.md` | | The only thing the two halves share. Changing it means changing both |

## Data flow

The diagram and the forward path below name the modules of `bridge-core` (`app/crates/bridge-core/src`) and
`procon-protocol`; the app's own thread flow is in "Desktop app" and in [APP-DESIGN.md](APP-DESIGN.md) section 4.2.

```mermaid
flowchart LR
    pad["Controller<br/>(HID, 250 Hz)"] -->|HID report| hid["hid.rs<br/>hid_read_timeout, blocking"]
    hid --> parse["parse.rs<br/>DualSense / DS4"]
    parse --> conv["convert.rs, imu.rs<br/>buttons, sticks, IMU"]
    conv --> enc["procon-protocol<br/>INPUT frame, CRC-8"]
    enc -->|"USB serial 921600 8N1"| rx["link.rs<br/>RX task"]
    rx --> parser["procon-protocol<br/>esp_parser"]
    parser --> store["procon-fw-core bridge<br/>store + timestamp"]
    store --> send["send task<br/>pace.rs, report.rs"]
    send -->|"0x30 report"| bt["Bluedroid HID device"]
    bt -->|"Bluetooth Classic"| sw["Switch 2"]
    sw -->|"output reports 0x01 / 0x10"| bt
    bt --> rumble["RUMBLE / STATUS / LOG / STATS"]
    rumble -->|serial| pcrx["rx.rs<br/>bridge-rx thread"]
```

Forward path, per controller report:

1. The controller report arrives (USB, 4 ms apart for a Scuf Omega in PS5 mode). The input thread is
   blocked in `hid_read_timeout` (8 ms) and wakes when the report lands. No polling, no sleep.
2. `parse.rs` extracts buttons, sticks and IMU from the DualSense or DS4 layout, with the pad's
   factory calibration when it serves one.
3. `convert.rs` and `imu.rs` map buttons, convert sticks to 12 bits, swap and rotate IMU axes into
   Switch units and build a 3-sample IMU window ending at the newest sample.
4. `procon-protocol` encodes the 45-byte INPUT payload into a 50-byte frame and the `bridge-input`
   thread (`pump.rs`) writes it to the serial port at once (a PING may go in the same write when
   measuring latency).
5. On the ESP32 `firmware/src/link.rs` reads the bytes in the RX task, `procon-protocol`'s `esp_parser` resyncs on
   `A5 5A` and checks the CRC, and `Bridge::on_input` (`procon-fw-core`) stores the INPUT with a time stamp.
6. The send task (`firmware/src/send.rs`, decisions in `Bridge::send_step`, timing rules in `pace.rs`) decides when
   the next 0x30 report goes out. `report.rs` builds it (timer, battery, buttons, sticks, vibrator byte, IMU with
   the gyro scaled by the real time since the last report).
7. `esp_bt_hid_device_send_report` hands it to the Bluedroid stack, which sends it over the Bluetooth
   Classic HID interrupt channel.

Return path: the Switch sends output reports (handshake subcommands, rumble, player lights). The
firmware answers subcommands itself from the virtual SPI flash in `spi_image.rs`, forwards rumble
bytes to the PC as `RUMBLE` frames, and reports its state as `STATUS` (once a second and on change),
`STATS` (once a second while connected) and `LOG` frames. The PC turns `RUMBLE` into a DualSense
or DS4 output report when the controller has motors.

## Threads and tasks

### PC: desktop app (`app/`)

| Thread | Where | Role |
|---|---|---|
| `bridge-input` | `bridge-core::pump` | Blocking `hid_read_timeout` (8 ms), parse, convert, encode, one overlapped `WriteFile` per report; keep-alive; PING; rumble to the pad. MMCSS "Games" priority, falling back to TIME_CRITICAL. No allocation, no shared lock, no logging per report |
| `bridge-rx` | `bridge-core::rx` | Overlapped `ReadFile` on the COM port, frame decoder, PONG time stamps, STATUS / STATS / LOG / RUMBLE into atomics and a ring. Priority HIGHEST |
| `bridge-supervisor` | `bridge-core::supervisor` | Device discovery, open and set-up of the pad and the port, pairing, CONFIG apply, reconnect, flash hand-off; a 30 Hz tick drains the rings and emits the events |
| `flash-worker` | `bridge-core::supervisor`, `firmware-flash` | On demand: the espflash job while the port is closed for the bridge |
| Tauri main and async pool | `app/src-tauri` | Window, tray, commands (channel sends only). The web view runs in WebView2's own processes and never sits in the input path |

All timing uses one `Instant` epoch (QPC). Hand-off between the threads is wait-free: `rtrb` rings, a
`triple_buffer` for the latest controller state, atomics.

### ESP32 (`firmware/`)

| Task | Core | Priority | Role |
|---|---|---|---|
| `link_rx` (`link.rs`) | 1 | 6 | Reads the UART, parses frames, answers PING at once, stores INPUT, applies COMMAND and CONFIG |
| `bt_send` (`send.rs`) | 1 | 8 | Wakes on a new INPUT or an `esp_timer` deadline, asks `Bridge::send_step` (rules in `pace.rs`) whether to send, builds and sends the 0x30 report. Higher than `link_rx`, so it preempts it |
| `bt_mgr` (`mgr.rs`) | 1 | 4 | Pairing, reconnect, NVS writes, anything that may block; the stuck-link watchdog (`watch.rs`: link up but no reports accepted -> repair, drop the link, restart) and the sniff refusal retries |
| `bt_status` (`status.rs`) | 1 | 3 | STATUS and STATS once a second |
| Bluedroid BTC / BTU, Bluetooth controller, `esp_timer` | 0 | 18 / 19 / IDF | Radio and host stack, kept away from the UART and send path |

Cross-task state is a set of atomic 32-bit settings (`procon-fw-core` `settings.rs`) and one stored INPUT frame.
`firmware/components/procon_bt_shim/bt_shim.c` is the only file built with the Bluetooth component's private
includes; it runs code in the BTC task to change the link policy (sniff) of the live connection, and reaches into
the stack's HID, L2CAP and power-manager records to clear the state a dropped link leaves behind (see
`firmware/README.md`, "Connected but nothing works").

## Desktop app

The app (`app/`, [README](../app/README.md), full design in [APP-DESIGN.md](APP-DESIGN.md)) is a Cargo workspace plus a
front-end:

| Part | Where | Job |
|---|---|---|
| `procon-protocol` | `app/crates/procon-protocol` | Frames, CRC-8, decoder, INPUT packing, STATS / PONG / STATUS parsing, the CONFIG key table. No I/O. The contract is [PROTOCOL.md](PROTOCOL.md) |
| `bridge-core` | `app/crates/bridge-core` | Everything between the controller and the serial port: HID discovery and parsing, button / stick / IMU conversion, rumble decode, the serial link (own overlapped COM port on Windows), the supervisor state machine, pairing, latency statistics, settings. No Tauri types |
| `firmware-flash` | `app/crates/firmware-flash` | Flashes the ESP32 from images in memory with espflash as a library; checks the images and the chip first |
| Shell | `app/src-tauri` | Tauri 2: commands, events, tray, autostart, single instance, settings file, logs, the embedded firmware images |
| Front-end | `app/src` | React 19 and zustand, canvas graphs; it only reads snapshots and sends commands. `?mock` runs it on a fake backend (`mock.ts`) |

The app began as a port of a Python bridge that was removed in 0.4. What that bridge computed (protocol bytes,
conversion, IMU window, rumble decode, latency text) is kept as frozen golden JSON fixtures
(`app/crates/*/tests/golden/`) that the Rust tests replay byte for byte; a SHA-256 test fails when one is edited. A
deliberate change adds a new fixture instead (see [CONTRIBUTING.md](../CONTRIBUTING.md)).

The bridge runs in Rust from the moment the app starts (also from Windows startup with the window hidden); the
page is not needed for it to stream. A release build is made by CI and published as a draft ([RELEASE.md](RELEASE.md)).

## Timing budget

One state change, from a button press to the Switch, passes these stages:

| Stage | Time | Basis |
|---|---|---|
| Controller to its USB receiver | about 4.4 ms for a Scuf Omega | third-party figure (gamepadla); not part of this project |
| Wait for the next HID report | 0 to 4 ms (250 Hz) | design; 247 reports/s *measured* |
| PC parse, convert, encode, write | 0.03 ms average, 0.16 ms max with the Python bridge (*measured* with `--no-serial`, so without the real `WriteFile` call); 0.018 ms average for the app with the real write ([LATENCY.md](LATENCY.md)) | *measured* |
| Serial transfer of one 50-byte INPUT frame | 0.54 ms | *computed*: 50 bytes x 10 bits at 921600 baud |
| ESP32 receive and hand-off to the send task | tens of microseconds | design: FIFO threshold 16 bytes, RX timeout 2 symbols (about 22 us) |
| Wait in the ESP32 for the report gap | 0 to gap; 4 ms average at the default 6 ms gap (with 4 ms INPUT frames that is one report per second frame, 125 a second) | *computed*; about 0.35 ms average age of the carried INPUT with arrival alignment in the host simulation (`pace::tests`) |
| Enqueue into the Bluetooth stack | unknown | reported in STATS (offsets 10 and 12); needs hardware |
| Bluetooth controller queue, sniff wait, air time | unknown | needs hardware |
| Switch processing | unknown | not controllable |

The `est` figure of the app's Latency section (and of `headless`) adds the PC time, half the serial round trip and the ESP32
wait and enqueue times. It is a lower bound that stops where the Bluetooth stack takes over. The
end-to-end number comes only from the camera test in [LATENCY.md](LATENCY.md).

The main levers, all at run time (the app's Settings or `headless --set`, see [PROTOCOL.md](PROTOCOL.md) key 0x01 to 0x04): the
minimum gap between 0x30 reports (`gap`), send on arrival versus fixed cadence (`mode`), gyro
scaling for the shorter report interval (`gyro`), and whether sniff mode is allowed (`sniff`).
The firmware backs the gap off by itself when the stack refuses reports (congestion).

## Where to change what

| I want to change... | Look at |
|---|---|
| Support another controller or report layout | `app/crates/bridge-core/src/{parse,hid,discovery}.rs` and their tests; a changed default behaviour gets a new golden fixture, never an edited one |
| Button mapping, stick or IMU conversion | `app/crates/bridge-core/src/{convert,imu}.rs`; the frozen `tests/golden/{convert,imu}.json` must keep passing for the default path |
| Serial frame format, a new frame type or config key | `docs/PROTOCOL.md` **first**, then `app/crates/procon-protocol` (the CONFIG key table is one row per key, and the firmware's `esp_parser` is there too) and, in `app/crates/procon-fw-core`, `rtcfg.rs` / `settings.rs` / `bridge/cmd.rs`; both sides and their test suites in the same PR |
| What the app shows or sends (screens, settings, commands, events) | `app/src` (front-end), `app/src-tauri/src/commands.rs`, payload types in `app/src/api.ts`; design in `docs/APP-DESIGN.md` sections 9 and 10 |
| Bridge threads, pairing, reconnect, flashing in the app | `app/crates/bridge-core/src/{pump,rx,supervisor,pairing}.rs`, `app/crates/firmware-flash` |
| App release, installer, version | `docs/RELEASE.md`, `.github/workflows/release.yml`, `app/scripts/` |
| Command line options (`headless`, `procon_input`) | `app/crates/bridge-core/examples/{headless,procon_input}.rs` |
| Reconnect logic, priorities | `app/crates/bridge-core/src/{supervisor,sys}`, `pump.rs` |
| Latency numbers | `app/crates/bridge-core/src/stats.rs`, STATS fields in `app/crates/procon-fw-core/src/stats.rs` |
| When and how fast Bluetooth reports are sent | `app/crates/procon-fw-core/src/pace.rs` (pure logic, host-tested), `bridge/send.rs` (send decisions), `firmware/src/send.rs` (send task), defaults in `tunables.rs` |
| Content of a 0x30 / 0x21 report, subcommand replies | `app/crates/procon-fw-core/src/report.rs` |
| What the Switch reads from the "controller" (colors, calibration, serial) | `app/crates/procon-fw-core/src/spi_image.rs` |
| Pairing, reconnect, sleep handling, host presence (standby), SDP / Class of Device | `app/crates/procon-fw-core/src/bridge/` (decisions; `standby.rs` for host presence), `firmware/src/bt/bluedroid/` (the stack side) |
| Sniff mode / link policy | `app/crates/procon-fw-core/src/bridge/sniff.rs`, `firmware/components/procon_bt_shim` |
| A new board, or the controllers' boards table | `boards/<id>/board.toml` and `docs/BOARDS.md` |
| Which controllers are supported and how their reports are read | `docs/CONTROLLERS.md` |
| Firmware logic (state machine, pacing, reports) | `app/crates/procon-fw-core` (host simulation in `tests/sim.rs`); the ESP-IDF glue is `firmware/src` |
| UART driver, RX task | `firmware/src/link.rs`, `firmware/src/platform/espidf/uart_link.rs` |
| Build settings, Bluetooth stack options | `firmware/sdkconfig.defaults`, `firmware/Cargo.toml`, `app/crates/procon-fw-core/src/tunables.rs` (`PROCON_*` build variables) |
| CI, releases | `.github/workflows/ci.yml` (jobs listed in `docs/RELEASE.md`), `.github/workflows/release.yml` |

The firmware rules (`procon-fw-core`, with `procon-protocol`) are `no_std`, allocation-free and unit tested on the host
(`cargo test -p procon-fw-core`), including a simulation of the whole bridge state machine. What needs ESP-IDF
(`firmware/src`, the C shim) is only build-checked in CI. Keep logic in the crate when you can, so it stays testable.
