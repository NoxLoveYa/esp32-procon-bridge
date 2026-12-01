# Procon Bridge (desktop app)

The Windows app of [esp32-procon-bridge](../README.md). It reads a PlayStation-style controller (SCUF Omega
receiver in PS5 mode, DualSense, DualSense Edge, DualShock 4), converts it to Switch Pro Controller values and
streams one INPUT frame per controller report over USB serial to the ESP32 that pairs with a Nintendo Switch 2.
It also pairs, applies the ESP32 settings, shows the controller and the latency live, flashes the firmware and
sits in the system tray. It replaces the Python bridge in [`../pc/`](../pc/README.md), which stays as the reference
implementation and the test oracle.

> **Status: experimental.** Built and tested on a host. One hardware run on a dev PC (Scuf Omega, ESP32, Switch 2:
> flash from the app, pairing kept, streaming 125 reports a second, PC time 0.018 ms against Python's 0.058 ms) is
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
section flashes it (or flashes a PlatformIO build folder). The close button hides the window to the tray and the
bridge keeps running; quit from the tray icon.

| What | Where |
|---|---|
| Settings (`settings.json`) | `%APPDATA%\dev.proconbridge.app\` |
| Logs (`procon-bridge.<date>.log`, last 7 days) | `%LOCALAPPDATA%\dev.proconbridge.app\logs\` |
| Launch on Windows startup | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value ends with `--minimized` |

## Layout

```
app/
  Cargo.toml  Cargo.lock       Cargo workspace (version lives here, see "Version")
  crates/
    procon-protocol/           serial frames, CRC-8, decoder, CONFIG key table (no I/O)
    bridge-core/               HID, parsers, conversion, IMU, rumble, serial link, supervisor, stats, settings
      examples/headless.rs     command-line runner: same per-second lines and summary as `bridge.py --latency`
    firmware-flash/            espflash wrapper: manifest, image checks, flash job, progress
      examples/flash_cli.rs
  src-tauri/                   Tauri 2 shell: commands, events, tray, autostart, settings file, logging
    firmware/                  staged firmware images, embedded in the exe (git-ignored)
  src/                         React 19 + zustand front-end (Vite)
  scripts/                     run-tests.mjs, stage-firmware.ps1, portable.ps1, version.mjs
  tools/golden/                Python generators of the golden test vectors (run against ../pc)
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
# from a local PlatformIO build (cd ..\firmware; pio run -e esp32dev) ...
.\scripts\stage-firmware.ps1 -From ..\firmware\.pio\build\esp32dev
# ... or from the CI artifact `esp32dev-firmware`, unpacked into a folder
.\scripts\stage-firmware.ps1 -From C:\path\to\esp32dev-firmware
```

`src-tauri/build.rs` embeds the images only when all four files (`bootloader.bin`, `partitions.bin`,
`firmware.bin`, `manifest.json`) are in `src-tauri/firmware/`. The script reads the firmware version from
`firmware/src/main.c` and the offsets from `firmware/partitions.csv`, and fails when the layout the flash crate
protects has changed.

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
`no-controller`) to jump to a state, or use the Mock panel on the page. Outside Tauri the mock is used even without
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

With a board, `--port COMx` replaces `--no-serial`; it prints the same lines as `python pc/bridge.py --latency`.

### Golden vectors: the Python rule

The Rust port must give the same bytes as `pc/`. The JSON files under `crates/*/tests/golden/` are generated
from the Python code and replayed by the Rust tests.

**When behaviour that exists in both (protocol, conversion, IMU, rumble, latency statistics) changes: change the
Python first, regenerate the goldens, and fix the Rust until `cargo test` passes.** Never edit a golden file by
hand and never loosen a Rust test to make it pass.

```powershell
python -I tools/golden/gen_protocol.py            # rewrite the JSON
python -I tools/golden/gen_convert.py
python -I tools/golden/gen_stats.py
python -I tools/golden/gen_protocol.py --check    # "protocol.json up to date", exit 1 on drift (CI does this)
```

Details: [`tools/golden/README.md`](tools/golden/README.md).

## Version

The version is the same in `package.json`, `package-lock.json`, `src-tauri/tauri.conf.json`, `Cargo.toml`
(`[workspace.package]`) and the workspace crates' entries in `Cargo.lock`. One script reads or writes all of them:

```powershell
node scripts/version.mjs check                    # exit 1 and the list of mismatches (CI runs this)
node scripts/version.mjs set 0.4.0                # write the new version everywhere
```

How to cut a release: [`../docs/RELEASE.md`](../docs/RELEASE.md).

## License

[GPL-3.0](../LICENSE). Rust and npm dependencies are listed in [`../THIRD_PARTY.md`](../THIRD_PARTY.md).
