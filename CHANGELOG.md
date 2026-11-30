# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.2.0] - 2026-11-30

First public release. **Experimental: unit tested on a host, not yet verified on a real
Switch 2.**

### Added

- PC bridge (`pc/`): reads DualSense, DualSense Edge, DualShock 4 and SCUF Omega (receiver in PS5
  mode) HID reports, converts buttons, sticks, gyro and accelerometer to Switch Pro Controller
  values and streams INPUT frames over USB serial at 921600 baud, one per controller report.
  Reconnects to the controller and the serial port by itself.
- ESP32 firmware (`firmware/`): ESP-IDF 5.5 / Bluedroid Classic HID device that pairs with a console as
  a Pro Controller, answers the handshake from a virtual SPI flash, builds 0x30 reports from INPUT
  frames, handles Switch sleep, reconnect and pairing reset, forwards rumble to the PC.
- Runtime tuning with `--set gap|mode|gyro|sniff|reset` (serial CONFIG frames, saved in NVS):
  minimum report gap, send mode, gyro scaling and Bluetooth sniff mode, without reflashing.
- Congestion back-off, arrival alignment and keep-alive logic for low-latency report pacing.
- Latency measurement with `--latency` and `--latency-seconds`: PC processing time, serial
  round trip (PING/PONG), ESP32 wait and Bluetooth stack enqueue time (STATS frames), and a
  lower-bound estimate. `--no-serial` measures the PC side alone.
- Serial protocol contract (`docs/PROTOCOL.md`), hardware test plan (`docs/LATENCY.md`),
  architecture notes (`docs/ARCHITECTURE.md`).
- 168 Python tests (`python -m pytest pc`) and a firmware host test suite (`pio test -e native`,
  127 cases).
- GitHub Actions CI, issue forms (bug report, hardware test report), contributing guide, code of
  conduct, security policy.

### Known limitations

- Never run against a real Switch 2: Switch 2 compatibility of the ESP32 Bluetooth Classic stack is
  unproven, and no end-to-end latency has been measured. See `firmware/README.md`, "Known
  limitations".
- Rumble is best effort and not implemented over Bluetooth-connected controllers.
- The ESP32 cannot wake a sleeping console.

[0.2.0]: https://github.com/NoxLoveYa/esp32-procon-bridge/releases/tag/v0.2.0
