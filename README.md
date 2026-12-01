# esp32-procon-bridge

[![CI](https://github.com/NoxLoveYa/esp32-procon-bridge/actions/workflows/ci.yml/badge.svg)](https://github.com/NoxLoveYa/esp32-procon-bridge/actions/workflows/ci.yml)
[![License: GPL v3](https://img.shields.io/badge/license-GPL--3.0-blue.svg)](LICENSE)
![Status: experimental](https://img.shields.io/badge/status-experimental-orange.svg)

Use a PlayStation-style controller on a **Nintendo Switch 2**, with gyro, at the lowest latency
the hardware allows.

The controller is read by a PC, converted to Nintendo Switch Pro Controller values, sent over a USB
serial cable to a cheap ESP32 board, and the ESP32 pretends to be a Pro Controller over Bluetooth
Classic. It is built and tuned for the **SCUF Omega** (wireless receiver in PS5 mode). The DualSense,
DualSense Edge and DualShock 4 are supported too.

On the PC side you run the **Procon Bridge app** for Windows ([`app/`](app/README.md)): it pairs, shows the
controller and the latency live, applies the ESP32 settings, flashes the firmware and lives in the system
tray. A command-line runner of the same bridge ships as a cargo example (see
[Command line](#command-line)).

> **Status: experimental.** The app and the firmware logic are unit tested on a host (Rust and front-end tests for
> the app; for the firmware, the ported cases of the former C test suites and a simulation of the whole state
> machine) and the firmware builds, but **the full
> chain has not been verified on a real Switch 2 yet.** Switch 2 compatibility of the ESP32 Bluetooth stack
> is unproven, and every latency figure below that involves the console is a prediction, not a measurement.
> **Help wanted:** if you have an ESP32 and a Switch 2, please run the
> [latency test plan](docs/LATENCY.md) and report what happens with the
> [hardware test report](https://github.com/NoxLoveYa/esp32-procon-bridge/issues/new?template=hardware_test_report.yml)
> form, including failures.

## How it works

```
  SCUF Omega /          PC (app/)                    ESP32 (firmware/)             Switch 2
  DualSense / DS4
 +--------------+  USB  +--------------------+  USB serial   +--------------------+  Bluetooth  +-----------+
 |  controller  |======>| read HID reports,  |==============>| emulate a Pro      |============>| sees a    |
 |              | HID   | convert buttons,   | INPUT frames  | Controller, send   | Classic HID | Pro       |
 |              | 250Hz | sticks, gyro       | 921600 8N1    | 0x30 reports       |             | Controller|
 +--------------+       |                    |<==============|                    |<============|           |
                        +--------------------+ STATUS / LOG /+--------------------+ rumble,     +-----------+
                                               STATS / RUMBLE                       handshake
```

One INPUT frame goes out for every controller report (250 per second for a Scuf Omega), the ESP32
answers the Switch's handshake and sends 0x30 input reports at a rate set at run time. Details in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md); the serial contract is
[docs/PROTOCOL.md](docs/PROTOCOL.md).

## What you need

- A PlayStation-style controller: SCUF Omega with its receiver in **PS5 mode** (the design target),
  DualSense, DualSense Edge or DualShock 4 (USB). A controller in Xbox or generic mode is not
  supported: it has no PlayStation IMU.
- A **classic ESP32-WROOM-32** dev board with a USB-UART chip (CP2102 or CH340), for example the
  Elegoo ESP32 starter kit board. The S2, S3, C3 and C6 chips do **not** work: only the original ESP32
  has Bluetooth Classic.
- A USB cable for the ESP32.
- A **Windows 10 or 11 PC** for the app (it also needs the WebView2 runtime, part of Windows 11 and of
  current Windows 10).
- A Nintendo Switch 2 (a Switch 1 uses the same Pro Controller protocol but is not the target).

## Quick start

1. **Install the app.** Download `Procon-Bridge_<version>_x64-setup.exe` (per user, no administrator rights) or
   the portable zip from the [releases page](https://github.com/NoxLoveYa/esp32-procon-bridge/releases).
   The files are not code signed, so Windows SmartScreen warns: click **More info**, then **Run anyway**.
   No release is published yet; until then build it yourself, see [app/README.md](app/README.md).

2. **Flash the firmware.** Plug in the ESP32 and the controller and start the app. A board without the bridge
   firmware shows a banner; open **Firmware** and click **Flash bundled firmware**. The images are inside the
   app, so you need no toolchain. (Building the firmware yourself: Rust and the esp toolchain, `cd firmware`,
   `cargo build --release`, see [firmware/README.md](firmware/README.md).)

3. **Pair with the Switch 2** (first time only). On the Switch 2 open
   **HOME -> Controllers -> Change Grip/Order** and leave it open, click **Pair** in the app, and when the
   Switch asks press L + R on the controller. Next times: power the ESP32 and start the app with a controller
   connected; it connects by itself and can start with Windows. The Switch sees the controller only while the
   app runs with a controller connected: the ESP32 stays hidden (standby) otherwise, and drops the link 2 s
   after the app or the controller goes away.

4. **Tune and measure** (optional): the **Settings** section holds the report gap, the send mode, the gyro scaling and
   power saving; the **Latency** section shows the numbers live and copies the summary.

The close button hides the app to the tray and the bridge keeps running; quit from the tray icon.

### Command line

The same bridge runs without a window as the `headless` example of `bridge-core` (needs [Rust](https://rustup.rs/);
every option is in the header of
[`app/crates/bridge-core/examples/headless.rs`](app/crates/bridge-core/examples/headless.rs)):

```
cd app
cargo run -p bridge-core --release --example headless -- --list
cargo run -p bridge-core --release --example headless -- --port COM5 --pair
cargo run -p bridge-core --release --example headless -- --port COM5 --set gap=8 --set mode=1 --seconds 60
```

`procon_input` is a test tool for the firmware: it sends scripted button presses with no gamepad
(`cargo run -p bridge-core --example procon_input -- --help`).

Replace `COM5` with your ESP32's port. Only one program can hold the COM port at a time: close the app first.
See [firmware/README.md](firmware/README.md) for pairing problems.

## Latency

Lowest latency is the main goal, and the design choices follow from it: an INPUT frame is sent for
every controller report with no batching, the ESP32 UART hands a frame to its receive task right
after the last byte, the send task preempts the receive task, Bluetooth sniff mode can be refused, and the report spacing can be changed
at run time (the app's Settings, or `--set gap=N` of `headless`) without reflashing.

What is measured so far (Scuf Omega receiver in PS5 mode on Windows 11, first with the original Python bridge and
no ESP32; the app's own run is in [docs/LATENCY.md](docs/LATENCY.md)):

| Part | Measured |
|---|---|
| Controller reports | about 247 per second, 4.0 ms interval |
| PC processing (HID read to serial write returned) | 0.03 ms average, 0.16 ms max |

What is designed but **not yet measured on hardware**: the ESP32 side (serial round trip, wait
before the send call, Bluetooth stack enqueue time) and the whole chain to a Switch 2. The app's Latency
section (and `headless`) shows those numbers per second once the hardware is connected, and the `est` figure is a
**lower bound**: it stops where the report is handed to the Bluetooth stack and does not include
Bluetooth controller queueing, sniff waits, air time or the Switch's processing. The only end-to-end
figure is the 240 fps camera test in [docs/LATENCY.md](docs/LATENCY.md).

## Documentation

| Doc | Contents |
|---|---|
| [app/README.md](app/README.md) | Procon Bridge desktop app: install, build, develop with the mock backend, test, frozen golden fixtures |
| [docs/APP-DESIGN.md](docs/APP-DESIGN.md) | Design of the app: threads, data flow, flashing, front-end, work packages |
| [docs/RELEASE.md](docs/RELEASE.md) | How a release is built and published, CI jobs, the unsigned installer |
| [docs/CONTROLLERS.md](docs/CONTROLLERS.md) | Supported controllers, button map, gyro conversion, rumble, troubleshooting an unknown adapter |
| [docs/BOARDS.md](docs/BOARDS.md) | Supported boards, the board file format, how to add a board |
| [firmware/README.md](firmware/README.md) | ESP32 firmware (Rust on ESP-IDF, with a small C shim for Bluedroid): build, flash, pairing, behaviour, known limitations |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Components, data flow, threads, timing budget, where to change what |
| [docs/PROTOCOL.md](docs/PROTOCOL.md) | Serial contract between the two halves |
| [docs/LATENCY.md](docs/LATENCY.md) | Hardware test plan and results table |
| [THIRD_PARTY.md](THIRD_PARTY.md) | Reference material used, and licenses |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Dev setup, tests, how to report hardware results |
| [CHANGELOG.md](CHANGELOG.md) | Release notes |

## Contributing

Issues, hardware test reports and pull requests are welcome. Start with
[CONTRIBUTING.md](CONTRIBUTING.md). Everyone taking part is expected to follow the
[Code of Conduct](CODE_OF_CONDUCT.md). Security issues: see [SECURITY.md](SECURITY.md).

## License

[GPL-3.0](LICENSE). No third-party source code was copied; see [THIRD_PARTY.md](THIRD_PARTY.md) for
the references the protocol knowledge comes from.

## Disclaimer

This project is not affiliated with, endorsed by or sponsored by Nintendo, Sony or SCUF Gaming /
Corsair. Nintendo, Nintendo Switch, Switch 2 and Pro Controller are trademarks of Nintendo.
PlayStation, DualSense and DualShock are trademarks of Sony Interactive Entertainment. SCUF and Omega
are trademarks of their owners. All other trademarks belong to their respective owners. Names are
used only to describe compatibility. You use this software at your own risk; using unofficial
controller emulation may conflict with a console's or a game's terms of use.
