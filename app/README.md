# Procon Bridge (desktop app)

The Windows app of [esp32-procon-bridge](../README.md). It reads a PlayStation-style controller (SCUF Omega
receiver in PS5 mode, DualSense, DualSense Edge, DualShock 4), converts it to Switch Pro Controller values and
streams one INPUT frame per controller report over USB serial to the ESP32 that pairs with a Nintendo Switch 2.
It also pairs, applies the ESP32 settings, shows the controller and the latency live, flashes the firmware and
sits in the system tray. It replaced the Python bridge that the project started with; that bridge was removed in
0.4 and the behaviour it defined lives on in the frozen golden fixtures (see "Golden fixtures").

> **Status: experimental.** Built and tested on a host. One hardware run on a dev PC (Scuf Omega, ESP32, Switch 2:
> flash from the app, pairing kept, streaming 125 reports a second, PC time 0.018 ms against the Python bridge's 0.058 ms) is
> recorded in [`../docs/RELEASE.md`](../docs/RELEASE.md) and [`../docs/LATENCY.md`](../docs/LATENCY.md); the rest of
> the checklist in [`../docs/APP-DESIGN.md`](../docs/APP-DESIGN.md) section 12.3 (hot-plug, sleep, long play) is open.

## Use it

Download the installer or the portable zip from the
[releases page](https://github.com/NoxLoveYa/esp32-procon-bridge/releases) (see
[`../docs/RELEASE.md`](../docs/RELEASE.md) for what a release holds).

- **Installer** (`Procon-Bridge_<version>_x64-setup.exe`): per user, no administrator rights.
- **Portable** (`Procon-Bridge-<version>-portable.zip`): unzip and run `procon-bridge.exe`.

The files are not code signed, so Windows SmartScreen shows "Windows protected your PC" (and "Unknown
publisher" on the installer). Click **More info**, then **Run anyway**. The app needs the WebView2 runtime, which
is part of Windows 11 and of current Windows 10.

The ESP32 firmware of the same release is inside the exe: a board without it shows a banner, and the **Firmware**
tab flashes it (or flashes a folder of firmware images you built). The close button hides the window to the tray and the
bridge keeps running; quit from the tray icon.

### The screens

One controller, one ESP32, one Switch. The title bar has the **Bridge** switch (on: the app reads the controller and
streams to the board). The tabs are:

- **Live**: a status band that says what is going on in a sentence with its one action (Start, Retry, Flash firmware,
  Pair…), the player lights, and the chain controller → ESP32 board → Switch. Under it the controller, live, with both
  sticks and both triggers (the amber mark is the press point), and at the right the latency (big number, a
  minute of history, where the time goes), the touchpad, and the two settings you touch while playing. Hover a part of
  the chain, or Tab to it, for the USB id, chip and BD address (the Firmware tab lists the chip and BD address too).
- **Latency**, **Firmware** and **Log** as before.
- **Settings** (button at the right of the tabs) opens a drawer next to the live view: change a value and watch the
  sticks, the press point or the touchpad curve react. Type in the search box to find a setting by its name or by what it
  does ("gap", "dead zone", "power"). **Show advanced** reveals the Touchpad fine-tune, Connection and Hardware groups.
  Changes apply at once and are saved; **Reset all…** puts every setting back to its default.

| What | Where |
|---|---|
| Settings (`settings.json`) | `%APPDATA%\dev.proconbridge.app\` |
| Logs (`procon-bridge.<date>.log`, last 7 days) | `%LOCALAPPDATA%\dev.proconbridge.app\logs\` |
| Launch on Windows startup | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value ends with `--minimized` |

## Touchpad mode

On a DualSense or DualShock 4 the touchpad can drive a stick (the SCUF Omega receiver puts its touch block one byte
earlier than a DualSense, report byte 32; checked on the real pad, see [`../docs/PARITY.md`](../docs/PARITY.md)). **Settings › Touchpad** has one
choice, **Touchpad does**:

- **Capture button** (default): pressing the touchpad is the Switch's Capture button, as before, and nothing else is read from the pad.
- **Moves left stick** / **Moves right stick** (`mode` joystick, `stick` left or right): a finger sliding on the touchpad
  moves that stick of the Switch by its *speed* (relative mapping, so lifting and re-landing does not jump). Finger speed
  goes through smoothing, a dead zone ("Ignore slow slides"), a response curve (Straight, Gentle start, S-curve, or a custom
  curve of 2 to 8 points you drag in the editor) and a max push ("Max stick push"), then joins the physical stick
  (**Add**, clamped to the circle, or **Stronger wins**). **Glide after lift** eases the stick back to the centre when the
  finger lifts. **Invert up/down** and the touchpad press (Capture, a press of the stick, or nothing) are settings too.
  Response and Sensitivity are in the Touchpad group; the rest is in **Touchpad fine-tune** (Show advanced).

Defaults (`mapping.touchpad` in `settings.json`): joystick off, right stick, power curve 1.5, sensitivity 1.0, deadzone
0.05, max deflection 1.0, smoothing 20 ms, release 40 ms, combine add, invert Y off, click Capture. At sensitivity 1
a swipe of 1.5 pad widths per second gives full deflection. The ranges and the maths are in
[`../docs/V2-DESIGN.md`](../docs/V2-DESIGN.md) section 6; Rust refuses a value outside them with one sentence
(`touchpad.sensitivity must be 0.1..10, got 12`), and the page checks the same ranges first (`src/ui/touchForm.ts`).

The live screen shows, when the touchpad moves a stick, the touchpad with the finger dots and an arrow for what the touchpad adds, a thin
arrow on the target stick's plot, and in the Settings drawer the curve editor with a dot for your finger on the curve. All of it
comes from the `live` event (`LiveFrame.ps.touch` and `LiveFrame.touch`). The page and Rust must draw the same curve:
`src/ui/touch_curve.fixture.json` holds what Rust computes for every curve kind, and `src/ui/touchCurve.test.ts` checks the
TypeScript against it to 1e-9. After a change to a curve in `bridge-core/src/touch.rs`:

```powershell
cargo test -p bridge-core --test touch -- --ignored --exact write_curve_fixture
```

With `?mock` the fake pad has a finger that swipes at different speeds, so the preview works without a controller; drag
on the touchpad box of the live view to put your own finger on it.

## Board detection

The app works out which board the ESP32 is, so it flashes the image that fits (design:
[`../docs/V2-DESIGN.md`](../docs/V2-DESIGN.md) sections 4 and 5.6; the INFO frame is in
[`../docs/PROTOCOL.md`](../docs/PROTOCOL.md)). The order, from the most to the least certain:

1. **Your choice**: **Settings › Hardware › Board type** has a list (Automatic, or a board of the registry). It is saved as
   `devices.board`. A board you choose is still checked against the chip before anything is written; a mismatch is
   refused, never forced.
2. **The firmware's INFO frame**: when the first STATUS arrives the app sends COMMAND `0x03` (again after 0.5 s and
   1 s). A firmware of protocol revision 2 (C 0.3.0, Rust) answers with its board, version, implementation (C or
   Rust), chip, revision and BD address; the Firmware tab and the tooltip of the chain show them, and the version is known
   right after a flash, without waiting for a boot line. A first boot reports the BD address as zero: the app asks
   again when the Switch side moves past pairing, and after 2, 4 and 8 seconds.
3. **A chip reading**: **Detect board** (Settings › Hardware; and every flash of a board that is only guessed) releases the port, reads the
   chip with espflash, resets the board once and reopens the port, so the Switch link drops for a few seconds. It never
   runs by itself while the bridge streams. A chip that cannot run the bridge (anything but a dual-core ESP32 with
   Bluetooth Classic: S2, S3, C-series, H2, P4, a single-core ESP32-SOLO) shows the sentence from
   `procon-boards::chips` and turns both Flash buttons off.
4. **A guess**: a firmware that does not answer INFO in 1.5 s is a *legacy firmware* (protocol 1, 0.2.x), which only
   ever ran on `esp32-devkit`; its version comes from the boot LOG when the app sees one. Otherwise the only board
   whose `usb.bridges` list the port's VID:PID is assumed. The serial ports the app offers are the union of those
   lists (`bridge-core::discovery::serial_vidpids`).

`bridge-state` carries `board` (`id`, `name`, `source`: `override`, `firmware`, `detected` or `assumed`), `detect` (the last
reading: `idle`, `running`, `found`, `unsupported`, `failed`, its message, the chip facts and the boards that fit) and, on
`esp`, `info` and `protocol`. `select_board` and `detect_board` are the two new commands; `firmware_info` also lists the
boards of the registry. The mock has a scenario for each case (`c-firmware`, `legacy-firmware`, `detected`,
`unsupported-chip`).

## Layout

```
app/
  Cargo.toml  Cargo.lock       Cargo workspace (version lives here, see "Version")
  crates/
    procon-protocol/           serial frames, CRC-8, decoder, CONFIG key table (no I/O)
    bridge-core/               HID, parsers, conversion, IMU, rumble, serial link, supervisor, stats, settings
      examples/headless.rs     command-line runner: per-second latency lines and a summary
      examples/procon_input.rs scripted INPUT source for firmware tests (no gamepad), see below
    firmware-flash/            espflash wrapper: manifest, image checks, flash job, progress
      examples/flash_cli.rs
  src-tauri/                   Tauri 2 shell: commands, events, tray, autostart, settings file, logging
    firmware/                  staged firmware images, embedded in the exe (git-ignored)
  src/                         React 19 + zustand front-end (Vite)
  scripts/                     run-tests.mjs, portable.ps1, version.mjs
```

How the threads, the data flow and the hand-offs fit together: [`../docs/APP-DESIGN.md`](../docs/APP-DESIGN.md)
(the design, with the work-package plan) and the "Desktop app" section of
[`../docs/ARCHITECTURE.md`](../docs/ARCHITECTURE.md). The serial contract with the firmware is
[`../docs/PROTOCOL.md`](../docs/PROTOCOL.md).

## Build

Needs Windows 10 or 11, [Rust](https://rustup.rs/) 1.95 or newer with the MSVC toolchain (Visual Studio Build
Tools, "Desktop development with C++": hidapi's C code is built with it), and Node.js 22. Tauri downloads NSIS
the first time it builds the installer. Run everything from `app/`.

```powershell
npm ci
```

Firmware images are optional for development. Without them the build still works and the app can only "Flash
from file". To embed the firmware, build or download it and stage it first:

```powershell
# from a local build: firmware\scripts\images.sh (see ..\firmware\README.md) writes firmware\out\<board>\ ...
cargo run -p firmware-flash --example stage -- --from ..\firmware\out
# ... or from the CI artifacts (firmware-<board> folders, each with a build.json), unpacked into one folder
cargo run -p firmware-flash --example stage -- --from C:\path\to\artifacts
```

`src-tauri/build.rs` embeds the images that `src-tauri/firmware/manifest.json` (schema 2) lists: `manifest.json` and
one folder of `bootloader.bin`, `partitions.bin`, `firmware.bin` per board. The `stage` example reads the version
from each `build.json` (`--impl rust` is the default; debug-log builds are skipped), checks every image against the
board's layout in `boards/<id>/`, and fails when it does not fit. `stage --to src-tauri/firmware --check` verifies a staged bundle.
How the bundle is built and released: [docs/RELEASE.md](../docs/RELEASE.md#staging-the-firmware-bundle).

```powershell
npm run tauri build     # target\release\procon-bridge.exe and the NSIS installer in target\release\bundle\nsis
npm run portable        # target\release\bundle\portable\Procon-Bridge-<version>-portable.zip
```

`npm run tauri build -- --no-bundle` builds only the exe.

## Develop

```powershell
npm run dev             # Vite on http://localhost:1422
```

Open **http://localhost:1422/?mock** in a browser. The page then talks to a fake backend (`src/mock.ts`) that walks
the same states and emits the same events at the same rates as the real bridge, so the whole UI can be built and
reviewed without a controller or an ESP32. Add `&scenario=<name>` (for example `pairing`, `port-busy`, `flashing`,
`no-controller`, `legacy-firmware`, `unsupported-chip`) to jump to a state, or use the Mock panel on the page. Outside Tauri the mock is used even without
`?mock`.

```powershell
npm run tauri dev       # the real app with hot reload; starts `npm run dev` itself
```

The single-instance plugin is only registered in release builds, so `tauri dev` runs next to an installed copy
(they share the settings folder and the controller, so stop the installed one while you test).

The Rust tests use fakes (a virtual clock, a fake HID device, a fake serial port and named pipes) and never open a
real device.

## Test

```powershell
npm run typecheck                                     # tsc --noEmit
npm test                                              # every src/**/*.test.ts, bundled with esbuild, run with node
npm run build                                         # tsc and Vite: writes dist/

cargo fmt --all --check
cargo clippy -p procon-protocol -p bridge-core -p firmware-flash --all-targets -- -D warnings
cargo test -p procon-protocol -p bridge-core -p firmware-flash
cargo test -p bridge-core --release --lib imu_drift   # the full 1200 s clock-drift runs
cargo test -p bridge-core --release --test no_alloc   # the hot path allocates nothing after warm-up
```

`dist/` must exist before anything compiles `src-tauri` (`npm run build` first). That is true for
`cargo clippy --workspace` and `cargo test --workspace` too. CI runs the three pure crates on Linux and Windows,
and the whole workspace on Windows.

Latency check without hardware (a fake 250 Hz pad, no serial port):

```powershell
cargo run -p bridge-core --release --example headless -- --fake-pad --no-serial --seconds 5
```

With a board, `--port COMx` replaces `--no-serial`; it prints the same per-second lines as the app's Latency tab.

Firmware tests without a gamepad: `procon_input` opens the port itself (DTR and RTS low, no reset), sends INPUT
frames at 250 Hz with the buttons you script, and prints LOG and STATUS frames and one STATS line per second. It
uses `procon-protocol` directly, not the supervisor. Close the app first.

```powershell
cargo run -p bridge-core --example procon_input -- --port COM3 --pair --press L+R --at 3 --hold 0.3 --duration 120
cargo run -p bridge-core --example procon_input -- --dump-frames 1     # no port: print and self-check the first frame
cargo run -p bridge-core --example procon_input -- --help
```

### Golden fixtures: frozen

The JSON files under `crates/*/tests/golden/` were generated from the Python reference bridge at commit `8950b84`
and are replayed by the Rust tests: protocol bytes and decoder events, report conversion, the IMU window, rumble
decoding and the latency text. The Python code is gone, so the files are the record of a second implementation.

**Never edit or regenerate them.** `tests/golden_frozen.rs` in `procon-protocol` and `bridge-core` pins each file
by SHA-256 and fails with "golden fixtures are frozen: never edit them; add a new fixture with a hand-checked
expectation instead". `*.json` is pinned to LF in `.gitattributes` so the hash is the same on every platform. A
deliberate behaviour change adds a new fixture with a hand-derived expectation and pins it in the same test; never
loosen a Rust test to make it pass. Details: the `tests/golden/README.md` of each crate.

## Version

The version is the same in `package.json`, `package-lock.json`, `src-tauri/tauri.conf.json`, `Cargo.toml`
(`[workspace.package]`) and the workspace crates' entries in `Cargo.lock`; the firmware follows it (`../firmware/Cargo.toml`
and its `Cargo.lock`). One script reads or writes all of them:

```powershell
node scripts/version.mjs check                    # exit 1 and the list of mismatches (CI runs this)
node scripts/version.mjs set 0.4.0                # write the new version everywhere
```

How to cut a release: [`../docs/RELEASE.md`](../docs/RELEASE.md).

## License

[GPL-3.0](../LICENSE). Rust and npm dependencies are listed in [`../THIRD_PARTY.md`](../THIRD_PARTY.md).
