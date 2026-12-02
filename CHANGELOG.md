# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.5.1] - 2026-12-02

### Fixed

- Firmware: the Switch dropped the controller every few seconds while Bluetooth audio (headphones) was connected to it.
  The Switch then asks for a 24-slot (15 ms) sniff instead of its usual 8 slots, and the firmware's default of keeping
  the link always active refused it, so the Switch ended the link (`acl disconnected, reason 0x113`) again and again. The
  new automatic power-saving default (CONFIG key 0x04 = 2, "Auto") accepts a long sniff and keeps the full report rate
  otherwise; `Off` (0, the old default) and `On` (1) are still there. The Bluetooth power saving setting in the app is
  now Off / Auto / On; a board with firmware older than 0.5.1 rejects Auto and the app says so. Also: the firmware drops a
  stale Bluetooth power-manager marker of the previous link (`power command pending on 0x81` next to `acl 0x80`). See
  `docs/PROTOCOL.md`, "Firmware behaviour: sniff, power saving auto".
- Firmware: headphones connected to the Switch left the link stuck 1 to 2 s after the Switch left a 24-slot sniff (every
  report refused, watchdog repair, drop, restart: about 25 s of drops per connection). Bluedroid's own power manager asked
  for a 10..18 slot sniff after every report and woke the Switch's 24-slot one to get it; with sniff allowed (Auto, On) it is
  now kept out of the link's mode changes, reports follow the sniff interval (one per 15 ms in a 24-slot sniff, kept for a
  second after the link leaves sniff), and a controller that returns no packet is restarted at 2.5 s instead of 4.5 s. Also:
  turning Auto on while the link already sniffs 16 slots or more accepts it (it used to refuse an 18-slot sniff).

## [0.5.0] - 2026-12-01

### Added

- App: the live controller shows which way the pad turns. Three blue arrows on the drawing (yaw above the touchpad, roll
  under the grips, pitch on both grips) point the way the pad turns, and grow and glow with the rate; below 8 °/s they
  are out, so a pad at rest shows nothing moving. The drawing also leans a few degrees (at most 12°) the way the pad is
  held, with a **Tilt** switch in the card header to turn that off. Under the triggers a readout gives yaw, pitch and
  roll in °/s, or "No motion data" without a controller.

### Changed

- Firmware version is now 0.5.0 (standby behaviour). The firmware version now follows the app version: `version.mjs`
  writes and checks `firmware/Cargo.toml` and `firmware/Cargo.lock` with the app files, so the app can tell an old
  board from a new one.
- Rust firmware: the ESP32 now shows up on the Switch only while the PC app runs with a controller connected. It
  used to page the bonded Switch at every boot and stream neutral input with the app closed, so the Switch showed a
  phantom controller. Now the PC counts as present while an INPUT frame arrived in the last 2 s (build tunable
  `PROCON_HOST_IDLE_MS`, `0` = the old behaviour). Without it the firmware is in standby: STATUS 0, not paging, not
  connectable, not discoverable (LOG `standby: waiting for input from the PC`). The first INPUT pages the Switch as
  before (`input from the PC: connecting to the Switch`). When INPUT stops for 2 s the firmware ends the Bluetooth link
  with an ACL disconnect (no virtual-cable unplug, the bond stays) and goes back to standby (`standby: no input from
  the PC for 2 s, Switch link released`); the stuck-link watchdog and the restart logic ignore this. A Switch that went
  to sleep still needs a button press, and pairing mode (COMMAND 0x01) still works with no INPUT. No wire protocol change,
  older apps keep working (the link lives while they stream). A link that will not drop is closed through the HID layer
  too and, after 10 s, the firmware restarts; a link that opens in standby is released at once with no STATUS 3; the
  firmware build refuses `PROCON_HOST_IDLE_MS` between 1 and 499. See `docs/PROTOCOL.md`, "Firmware behaviour: host
  presence and standby".
- App: the live screen reads "Standby: connect a controller to show up on the Switch" when the bridge runs, the ESP32
  reports STATUS 0 and no controller is open. (The app already sent INPUT only while a controller is open.)
- App: the window is redrawn as a live stage. The title bar has the app name, a "DualSense → Switch" summary and a
  **Bridge** switch (it replaces Start and Stop). Top tabs (Live, Latency, Firmware, Log) replace the nav rail and the
  footer goes. **Live** fits the window without scrolling: a status band (the headline, the player lights and the
  chain controller → ESP32 board → Switch), the controller large with its sticks and triggers, and a column with
  Latency, Touchpad and Quick settings. A **Settings** drawer docks at the right (it overlays in a window under 980 px)
  and the live view stays live beside it. It has a search over the settings' names, help and old names ("gap",
  "sniff"…), seven folding groups that remember if they are open (Controls, Touchpad, Touchpad fine-tune, Switch &
  pairing, Connection, Hardware, App), "Show advanced" for the three Advanced groups, and "Reset all…". Settings
  have plain names and one line of help: the touchpad has one "Touchpad does" choice (Capture button, Moves left
  stick, Moves right stick), the trigger press point is shown in %, and the four board values are "Send interval",
  "Send timing", "Gyro speed fix" and "Bluetooth power saving" under a **Connection profile** (see below; no new
  field in `settings.json`). The port, controller, USB id, report format and board type with "Detect board" are in
  Settings › Hardware, and the app preferences of the title-bar menu are in Settings › App. The mock backend now
  reports the firmware's real defaults (gap 6, send mode 1, gyro 2, sniff 0).
- App: the **Connection profile** names which board values you set, and never copies the firmware's defaults into
  `settings.json`. **Lowest latency** is nothing set (the board's own defaults, which also follow a firmware update),
  **Battery saver** is only Bluetooth power saving set, **Custom** appears when any other value is set. Picking a profile
  clears the other values. Each value shows the one in force with "board default" under it; a value you set has a
  **Use board default** link that clears only that one. Without a link to the board (or before it has reported its own
  values) the profile reads "Lowest latency (assumed)", and a value the board rejected shows as a warning on the
  folded Connection group.
- App: the USB id and the BD address are no longer on the live screen: the USB id is the tooltip (and hidden text for
  the keyboard) of the controller in the status band, and the chip and BD address are the tooltip of the board there
  and a line of the Firmware tab.
- App: the Send interval field sends when you press Enter or leave it, not on every digit (typing 12 no longer sends 1
  first). A settings drawer in a window under 980 px is a modal dialog (the page behind is inert, a click outside closes
  it, Tab stays inside), and the pairing dialog traps Tab, makes the rest of the app inert and gives the focus back.

### Fixed

- App and Rust core: a trigger press point of 0 is refused. It held ZL / ZR at all times (`l2 >= 0`), because the
  "0 %" end of the slider was a valid value. The slider now runs over the stored value 1..255 (shown as 1 to 100 %), so
  no position drifts when it is moved and the default 30 is always reachable; `set_settings` rejects 0, a settings
  file with 0 loads as 30 (with a warning in the log), and the controller drawing and the trigger bars use the same
  `>=` as the bridge.
- App: "Reset all…" said "All settings are back to their defaults" even when a step had failed. It stops at the first
  step that fails and names it. The raw controller report is switched off again when its section is closed.
- App: the Firmware tab crashed on the mock backend (and with no firmware answer yet) with "Maximum update depth
  exceeded" in the board card: a selector made a new empty list on every read. It uses one constant now.

## [0.4.0] - 2026-12-01

### Fixed

- Rust firmware (`firmware/`, V2): a CONFIG `0x04` or `0xFF` (or a debug command `0x73`, `0x75`, `0x77`)
  that arrived before Bluetooth was up, or after a failed Bluetooth start, aborted the firmware: the policy
  change was posted to the Bluedroid task, which does not exist yet, and `osi_thread_post` asserts. The
  bridge core now refuses to post while Bluetooth is not up (LOG `sniff policy change not queued: applies at
  the next connection`), and both the C firmware's `bt_btc_run` and the Rust shim's `shim_run` return false
  unless `esp_bluedroid_get_status()` is enabled.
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

- The golden fixtures (`app/crates/*/tests/golden/`, `procon-fw-core/tests/golden/`) are frozen: pinned by
  SHA-256, no generator. A deliberate behaviour change adds a new fixture with a hand-derived expectation
  (`tests/golden/README.md` of each crate).
- `procon_input` is a Rust example (`bridge-core/examples/procon_input.rs`) instead of `tools/procon_input.py`;
  it speaks protocol revision 2 and replaces the Python script.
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

### Removed

- The Python bridge `pc/` (sources, tests, README), the golden generators `app/tools/golden/`, the CI jobs
  `pc` and `golden-drift`, and `app/scripts/stage-firmware.ps1` (replaced by the `stage` example of
  `firmware-flash`). `tools/bt_inquiry.py` stays.
- **The C firmware** (the PlatformIO project: C sources, Unity tests, `platformio.ini`, `sdkconfig`) and its CI
  jobs `firmware-tests` and `firmware-build`, the generated-sdkconfig artifact and `check_sdkconfig.py`. The Rust
  firmware replaces it with the same behaviour (V2 work package 14, after the hardware parity run). The C code is
  in git history (last commit with it: `d7ca66d`); what it did stays recorded as the frozen fixtures
  `procon-fw-core/tests/golden/c_parity_*.json` (replayed by `c_frozen` without a C compiler) and the case list
  `tests/unity_tests.txt`. The `c-parity` feature and the `cc` dependency of `procon-fw-core` go with it, and so does
  the `stage` example's `--pio` option; `stage` bundles the Rust firmware by default (`--impl rust`).
- `procon-boards` rule 10 (the board's `partitions.csv` equals the C firmware's): the table is now only
  `boards/esp32-devkit/partitions.csv`, and `images.sh` pins its hash.

### Added

- **V2: protocol revision 2 and INFO.** COMMAND `0x03` makes the firmware answer with an INFO frame (`0x25`):
  implementation (C or Rust), version, board id, build tag, flags, chip revision and Bluetooth address. The
  firmware also sends it once after boot. `docs/PROTOCOL.md` has the layout; INFO is optional for a firmware,
  and the app works with revision 1 firmware that has none.
- **C firmware 0.3.0**: protocol revision 2 (INFO, the board id of the board it was built for). The last
  release of the C firmware (see Removed).
- **Touchpad joystick mode** in the app (`bridge-core::touch`): the pad's touchpad acts as a second stick
  (relative velocity, deadzone, curve, maximum deflection, combined with the physical stick by `add` or
  `max`). The default mode is unchanged and byte-identical to before.
- **Board framework**: one `boards/<id>/board.toml` per board (chip, flash, partitions, USB ids, pins,
  firmware features), validated by the new `procon-boards` crate (`cargo run -p procon-boards --example
  boards -- check ../boards`) and by CI, which also builds its matrix from the files. Design and how to add a
  board: `docs/BOARDS.md`.
- **Multi-board flashing**: the `firmware-flash` bundle manifest is schema 2 (one entry per board and
  implementation) and the `stage` example (`cargo run -p firmware-flash --example stage`) builds and checks
  the bundle from CI artifacts or a PlatformIO folder. The app detects the board on the connected chip, offers
  an override, and refuses a chip or an image that does not fit the board.
- **`procon-fw-core`** (`app/crates/procon-fw-core`): the firmware's logic in `no_std` Rust (settings,
  pacing, the Pro Controller report builder, the SPI image, the link watchdog, INFO, and the bridge state
  machine of the C firmware's `bt_hid.c`) behind small hardware traits. It was tested against the C modules by
  differential tests, and is tested against their frozen output (`tests/c_frozen.rs`) and by a deterministic
  simulation of the Bluetooth flows S01 to S15 (`tests/sim.rs`).
- **`firmware/`** (the Rust ESP-IDF firmware, version 0.4.0): runs `procon-fw-core` on the same Bluedroid stack
  (a small C shim keeps the Bluedroid internals), with a release and a debug-log build per board. It replaces the
  C firmware as the shipped one (the app bundles it); it was checked on the hardware parity run
  (`firmware/HW-PARITY-INPUTS.md`, results in `docs/PARITY.md`).
- `docs/CONTROLLERS.md`: the supported controllers, their report layouts and how to add one.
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

[Unreleased]: https://github.com/NoxLoveYa/esp32-procon-bridge/compare/v0.5.1...HEAD
[0.5.1]: https://github.com/NoxLoveYa/esp32-procon-bridge/releases/tag/v0.5.1
[0.5.0]: https://github.com/NoxLoveYa/esp32-procon-bridge/releases/tag/v0.5.0
[0.4.0]: https://github.com/NoxLoveYa/esp32-procon-bridge/releases/tag/v0.4.0
[0.2.0]: https://github.com/NoxLoveYa/esp32-procon-bridge/releases/tag/v0.2.0
