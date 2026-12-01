# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Fixed

- Firmware: the ESP32 was invisible to every Bluetooth inquiry. It entered *limited* discoverable
  mode, which makes Bluedroid write two inquiry access codes, but the ESP32 controller holds only
  one (it kept the limited one), so general inquiries got no answer. It now uses general
  discoverable mode and sets the Class of Device's 0x2000 bit itself (CoD `0x002508` as seen by the
  PC), and logs the controller's scan state (`hci ...` LOG lines).

- Firmware: a real Switch 2 paged the ESP32, authenticated, then dropped the link about 5 s later
  (HCI reason 0x13, `acl disconnected, reason 0x113`) in a loop, before any HID channel opened. The
  Switch opens the HID control (PSM 0x11) and interrupt (PSM 0x13) channels back to back; ESP-IDF's
  Bluedroid re-authenticates a peer without Secure Connections before it accepts the control channel
  (Bluetooth Impersonation Attack countermeasure), and in those 30 ms it rejects the interrupt channel
  ("incoming INTR without CTRL"), which the Switch never retries. The firmware now marks the link as
  mutually authenticated (`BTM_ACL_LEGACY_AUTH_SELF`) right after SSP, and for the stored host when its
  ACL link comes up, so the control channel is accepted at once. On the Switch 2 the handshake now
  runs (0x02, 0x08, SPI reads, 0x03, 0x04, 0x40, 0x30 player lights, 0x48, 0x21), STATUS reaches 4
  with player light 1, and the link held for 70 to 200 s in each test. Details: `firmware/README.md`,
  "Pairs, then drops at once".

- Firmware: after the Switch 2 dropped the link and the ESP32 reconnected, the link could stay stuck
  at "connected (handshake)": every 0x30 report refused (STATS `rep 0`, about 15 refused a second, the
  gap backed off to 100 ms), no handshake subcommands from the Switch, no buttons, for ever. The refusal
  is the HID layer's `HID_ERR_CONGESTED` (status 1, reason 8, now in the `send refused` LOG line). Its
  per-connection record is reset only for incoming connections, so a link that died while L2CAP was
  "congested" left the flag set for the next connection we open ourselves. The firmware now resets the
  HID flags when a link closes and before it connects, clears a stale congested flag when the link
  opens, and a **stuck-link watchdog** (`link_watch.c`) catches any such state: with the link up and
  fewer than 10 reports accepted in 1.5 s it repairs the HID flag and the power-manager state, after
  3.5 s drops the ACL link, and after the second drop without streaming in between restarts the
  firmware. It never sits at 0 reports a second again. Details: `firmware/README.md`, "Stuck link
  after a reconnection".
- Firmware: a Switch 2 terminates a link whose sniff request is refused while the link comes up (HCI
  reason 0x13, about 100 ms after the HID channels open, every time). Sniff is therefore always
  allowed at link set-up. With `--set sniff=0` (now the default) the link is made active once
  streaming starts: the sniff policy is cleared on the live link, and when Bluedroid's power manager
  does not wake the link (its "command pending" marker can stay set for ever) the firmware clears it
  again and sends HCI Exit_Sniff_Mode itself.

### Changed

- Firmware defaults: `sniff` 0 (active link once streaming runs) and `gap` 6 ms. In sniff at 15 ms
  the Switch 2 link carried about 65 reports a second with 2 refused a second; active it carries 125 a
  second (every second 250 Hz INPUT frame, the report follows its frame by 0.2 ms) with none refused
  over minutes. Gap 8 gives 114 a second, gap 4 about 190 with 0.5 refusals a second (each one a 45 ms
  pause), so 6 is the default; `--set gap=4` stays available.
- The PC side of the README, `CONTRIBUTING.md` and `docs/ARCHITECTURE.md` is now the desktop app; the Python
  bridge in `pc/` stays as the reference command-line implementation and the oracle of the app's tests. The
  protocol rule now covers three implementations (firmware, app, `pc/`) and the golden vectors.
- CI: the GitHub Actions used are on their current majors (Node 24 runtime: `checkout` 7, `setup-python` 7,
  `upload-artifact` 7, `cache` 6); new jobs for the app (see Added); the golden generators are linted with
  ruff next to `pc/`.

### Added

- **Desktop app 0.3.0** (`app/`, "Procon Bridge", Windows): the PC side as a Tauri 2 app in Rust and React,
  replacing the Python bridge for everyday use. It reads the controller (SCUF Omega receiver in PS5 mode,
  DualSense, DualSense Edge, DualShock 4), streams one INPUT frame per report over its own overlapped COM
  port on threads at MMCSS priority with no allocation in the hot path, pairs, applies and shows the ESP32
  settings (gap, mode, gyro, power saving), shows the controller, the Switch state and the player LEDs live,
  graphs the latency and copies the same summary text as `--latency`, flashes the ESP32 (bundled firmware or
  a PlatformIO build folder, optional erase of the pairing) and lives in the tray with close-to-tray,
  Windows startup and device hot-plug. The Rust crates are `procon-protocol`, `bridge-core` and
  `firmware-flash`; every numeric behaviour is checked byte for byte against `pc/` through golden vectors
  (`app/tools/golden`). Design: `docs/APP-DESIGN.md`. **Not verified on a real Switch 2 or on the target
  hardware yet**; its latency figures are targets.
- Release tooling: `.github/workflows/release.yml` (a `v*` tag builds the firmware and the app and creates a
  draft release with the NSIS installer, the portable zip, the firmware images and checksums),
  `app/scripts/portable.ps1`, `app/scripts/version.mjs` (one version in all files, checked in CI) and
  `docs/RELEASE.md`. The files are not code signed; SmartScreen warns.
- CI jobs `app-version`, `app-rust` (Ubuntu and Windows), `golden-drift`, `app-frontend`, `app-windows`
  (installer and portable zip as an artifact) and `docs-links` (`tools/check_md_links.py`), and Dependabot for
  Cargo and npm in `app/`.
- `tools/procon_input.py`: scripted INPUT source for the firmware (no gamepad needed): 250 Hz neutral
  frames, `--press L+R --at 3 --hold 0.3`, `--pair`, `--set`, `--reset`, `--command`, prints LOG, STATUS
  and STATS.
- Firmware `link_watch.c` with host tests (`test_link_watch`), the `send refused (status, reason)` LOG
  detail, and debug-build commands (0x70..0x77: disconnect, stress, fake stuck states, no-page window).
  The debug build's Bluedroid trace is now off while streaming (it flooded the log).
- Firmware debug build (`pio run -e esp32debug`): Bluedroid trace of HCI, BTM, L2CAP, SDP, GAP, HID
  device, BTA, BTIF and BTC sent to the PC as `LOG` frames (`src/debug_log.c`, `sdkconfig.debug`).
  The normal build is unchanged and quiet.
- `tools/bt_inquiry.py`: Windows Bluetooth Classic inquiry check (name, address, CoD, flags).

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
