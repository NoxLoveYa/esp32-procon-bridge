# Desktop app design: Procon Bridge for Windows

Technical design and build plan for the desktop app that replaces the Python PC bridge (`pc/`). The app
reads the controller, streams INPUT frames to the ESP32, pairs, applies settings, shows live readouts and
latency, flashes the firmware, and lives in the system tray with autostart. Back to the
[project README](../README.md); the serial contract stays [PROTOCOL.md](PROTOCOL.md).

> **Note (V2):** `pc/` was removed in 0.4; mentions of it in this document describe where the port came from. The
> golden generators (`app/tools/golden`) and the `golden-drift` job went with it: the JSON files are now frozen
> fixtures pinned by SHA-256 (see [V2-DESIGN.md](V2-DESIGN.md) section 7 and `app/crates/*/tests/golden/README.md`).
> The C firmware and its PlatformIO build went in 0.4 too: `firmware/` is now the Rust firmware, and mentions of the C
> sources, `.pio` folders and `stage-firmware.ps1` below describe the original plan.
> The body below is the original design and is kept as written.

> Status: implemented. The app is in [`app/`](../app/README.md) (Windows, Tauri 2; no release is published
> yet) and this document is the design and build plan it was made from, kept as written. The latency
> targets below were checked on hardware: the results are in [LATENCY.md](LATENCY.md) and
> [RELEASE.md](RELEASE.md).

## 0. Recommendation in short

Build a Cargo workspace in `app/` with two pure library crates (`procon-protocol`, `bridge-core`), one
flashing crate (`firmware-flash`), the Tauri 2 shell (`app/src-tauri`) and a React 19 front-end
(`app/src`). It copies the layout and conventions of the user's Better Cam app. The bridge runs entirely in
Rust on its own threads, started by Rust at launch (also from autostart with the window hidden). The web
view only reads snapshots and sends commands. Python stays in `pc/` as the reference implementation and
test oracle: a script generates golden vectors from it, and CI fails when the Rust port and Python
disagree.

| Decision | Choice | Reason in one line |
|---|---|---|
| Where the app lives | `app/` Cargo workspace (`crates/*`, `src-tauri`) + front-end at `app/` root | Same shape as Better Cam; leaves `pc/` and `firmware/` untouched |
| Python `pc/` | Keep as reference CLI and golden-vector oracle; frozen for features | Gives an exact behavioural oracle and a fallback until the app is verified on hardware |
| HID | `hidapi` 2.6.7, default features (vendored C hidapi on Windows) | Same C library and `hid_read_timeout` semantics as the measured Python path |
| Serial on Windows | Own overlapped COM port (~300 lines, `windows` crate); `serialport` 4.10.1 only for enumeration, Linux tests and espflash | `serialport` opens non-overlapped handles: a pending read on the RX thread serialises every write behind it |
| Writes | Fire-and-forget overlapped `WriteFile` from a 16-slot ring, PING+INPUT in one write | Same behaviour as pyserial `write_timeout=0`, which is the measured baseline; never blocks the input thread |
| Input thread priority | MMCSS "Games"/High, fallback `THREAD_PRIORITY_TIME_CRITICAL`; process HIGH while running | Keeps the Python tuning, plus a stronger class that is A/B-measured before it becomes the default |
| Hidden-window timer | `timeBeginPeriod(1)` + opt out of power throttling (`PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION`, EcoQoS off) | Windows 11 ignores the 1 ms timer request for a process with no visible window; the app sits in the tray |
| Hand-off to UI | `triple_buffer` (latest state), `rtrb` rings (samples, events), atomics (counters); 30 Hz `live`, 1 Hz `latency` events | Wait-free, no allocation, no lock shared with the UI |
| Settings | Rust-owned JSON in the app config folder, validated in Rust; ESP32 keys stored as "unset = firmware default" | The bridge must start from autostart without the page; leaves room for new firmware defaults |
| Flashing | `espflash` 4.7.0 as a library (`default-features = false, features = ["serialport"]`), images bundled from the CI firmware artifact, plus "flash from file" | No Python or PlatformIO on the user's PC; offsets come from `partitions.csv` |
| Numbers | Port float maths 1:1 in `f64`, Python `round()` as `round_ties_even`, Python `%` as `rem_euclid`, tilt constants from golden bits | Byte-identical INPUT payloads to Python for the same input timeline |
| Tests | Port all Python tests that apply, plus golden vectors, fakes, a no-allocation test; front-end store tests in Better Cam style | Behaviour stays the one already tested and documented |

## 1. Requirements and constraints

From the brief (decided, not reopened):

- Rust, Tauri 2, React 19, TypeScript, Vite, zustand; `tauri-plugin-autostart`, `tauri-plugin-single-instance`,
  tray icon, frameless dark window with acrylic (`decorations: false`, `transparent: true`,
  `windowEffects: acrylic`), `visible: false` start-to-tray.
- No Python at runtime. The bridge core is a Rust library on dedicated high-priority threads; the UI never
  sits in the input path.
- Features: pairing; start/stop; connection status; player LEDs; live latency numbers and graphs; persisted
  settings (gap, power saving/sniff, gyro mode, deadzone, trigger threshold, button layout); live
  controller view; firmware flashing; tray; start with Windows; automatic bridge start; automatic device
  detection with hot-plug.
- Lowest latency is the top priority.

From the repo:

- `docs/PROTOCOL.md` is a fixed contract. A protocol change updates both halves in one PR
  (`CONTRIBUTING.md`). The app becomes a third party to that rule (section 2.3).
- Another agent is changing `firmware/` now (Switch 2 reconnect stall, sniff/low-power defaults). The
  protocol is treated as stable; CONFIG defaults may change and new CONFIG keys may appear.
- Behavioural reference is `pc/`: 168 tests (19 protocol, 50 convert, 15 latency, 59 bridge plus
  parametrised cases). Documented behaviour to keep (`pc/README.md`): one INPUT per HID report with no
  batching; 8 ms keep-alive; PING every 100 ms written in front of an INPUT; IMU window anchored to the
  newest sample with drift-proof `ImuClock` and stall logic; stick scaling 2048 ± 1792; positional and label
  layouts; rumble decode, no output reports to the Scuf Omega (1B1C:3A29); STATS of 26 bytes (24-byte STATS
  ignored with one warning); DTR/RTS low on open so the board does not reset.
- Firmware images: CI already uploads `bootloader.bin`, `partitions.bin`, `firmware.bin` (artifact
  `esp32dev-firmware`). Flash layout: bootloader 0x1000 (ESP32 classic), partition table 0x8000, `factory`
  app 0x10000 (size 0x180000), NVS 0x9000 (0x6000) holds pairing keys and settings, 4 MB flash, upload
  speed 460800 (the PlatformIO project file and `partitions.csv` of the C firmware, then; now `boards/esp32-devkit/`).
- The firmware version is only visible in the boot LOG `procon-bridge x.y.z boot, reset reason n`
  (`firmware/src/main.c`). There is no version query in the protocol.
- License GPL-3.0 (repo `LICENSE`). Dependencies must be GPL-3.0 compatible (all listed below are MIT,
  Apache-2.0 or BSD).

From the user's apps (conventions to copy):

- Better Cam: Cargo workspace with `src-tauri` + `crates/*`, `[workspace.package]` and
  `[workspace.dependencies]`, release profile `opt-level 3, lto "thin", codegen-units 1,
  debug "line-tables-only", panic "unwind"`, dev profile `opt-level 2`, `.cargo/config.toml` with
  `+crt-static`; `windows = "0.62"`; `tauri-plugin-autostart = "2.7.0"`,
  `tauri-plugin-single-instance = "2.5.x"` (release builds only, debug skips it); tray with Show/Quit,
  left click shows; `AUTOSTART_ARG`, `launched_at_startup`, `close_to_tray` atomic; `CloseRequested`
  hides when close-to-tray; an `EventSink` that forwards engine events to `app.emit("kebab-name", payload)`;
  `src/api.ts` (one `api` object of `invoke` wrappers, typed payloads with snake_case fields),
  `src/store.ts` (zustand, high-rate data in its own small store like `useStats`), `src/components/*`,
  `src/ui/*.ts` pure helpers with `*.test.ts` bundled by esbuild and run with node; `scripts/portable.ps1`;
  `docs/RELEASE.md`; NSIS bundle; native file dialog in `file_dialog.rs`; hot-plug with
  `CM_Register_Notification` (`capture/hotplug.rs`); styles with `--bg`, `--accent: #2ee6d6`, hairlines,
  acrylic.
- Better Mic: same tray/autostart/single-instance setup in a single crate; `rtrb` 0.4 for real-time
  hand-off.

## 2. Repository layout

### 2.1 Tree

```
app/
  Cargo.toml                 workspace: members = ["crates/*", "src-tauri"]
  Cargo.lock
  .cargo/config.toml         +crt-static for x86_64-pc-windows-msvc (copied from Better Cam)
  .gitignore                 target, node_modules, dist, src-tauri/gen, src-tauri/firmware/*
  README.md                  build, run, test, release (WP9)
  package.json  package-lock.json  index.html  vite.config.ts  tsconfig.json
  scripts/
    run-tests.mjs            finds src/**/*.test.ts, bundles each with esbuild, runs with node
    stage-firmware.ps1       copies the 3 firmware .bin files + writes manifest.json (WP8)
    portable.ps1             portable zip (WP9, copied from Better Cam)
  tools/golden/              Python generators of golden vectors (run against ../../pc)
    golden_common.py  gen_protocol.py  gen_convert.py  gen_stats.py  README.md
  crates/
    procon-protocol/         frames, CRC-8, encode/decode, CONFIG key table, STATS/PONG/STATUS (no I/O)
    bridge-core/             HID, parsers, convert, IMU clock/window, rumble, pacing, serial link,
                             stats, supervisor, device discovery, hot-plug, Windows tuning
      examples/headless.rs   CLI runner: same per-second lines and summary as `bridge.py --latency`
    firmware-flash/          espflash wrapper: manifest, image checks, flash job, progress
      examples/flash_cli.rs
  src-tauri/                 Tauri shell: commands, events, tray, autostart, settings file, logging
    firmware/                (git-ignored) staged images embedded at build time
  src/                       React front-end
firmware/                    unchanged (ESP-IDF, PlatformIO)
pc/                          unchanged code; README gains a "reference implementation" note (WP9)
docs/APP-DESIGN.md           this file
```

The front-end sits at `app/` root next to `src-tauri`, exactly like Better Cam sits at its repo root.

### 2.2 `pc/`: keep as reference and oracle (recommended)

Options:

| Option | Cost | Risk | Rules out |
|---|---|---|---|
| A. Keep `pc/` as reference CLI and test oracle, frozen for features | Python CI job stays; protocol changes touch `pc/protocol.py` too | Low | Nothing |
| B. Delete `pc/` once the app reaches parity | Less to maintain | No oracle while the Rust port is new; no fallback before Switch 2 hardware verification of the app | Golden vectors from a live implementation |

Recommendation: A. `pc/` gets bug fixes only. New behaviour is built in the app first; if it changes
something Python also does (conversion, IMU, protocol), the same PR updates Python and regenerates the
goldens. Revisit B after the app passes the hardware checklist (section 12.3) on a real Switch 2.

### 2.3 Protocol rule update

`CONTRIBUTING.md` "Protocol changes" becomes: a PR that changes `docs/PROTOCOL.md` updates the firmware,
`app/crates/procon-protocol` (and what uses it), and `pc/protocol.py`, plus tests on all sides and the
regenerated goldens. WP9 makes this edit.

### 2.4 CI changes (`.github/workflows/ci.yml`, WP9)

Existing jobs stay (`pc`, `lint`, `firmware-tests`, `firmware-build`). New jobs:

| Job | Runner | Steps |
|---|---|---|
| `app-rust` | matrix `ubuntu-latest`, `windows-latest` | checkout; `dtolnay/rust-toolchain@stable` with `rustfmt, clippy`; `Swatinem/rust-cache@v2` (`workspaces: app`); Ubuntu: `apt-get install -y libudev-dev pkg-config`; `cargo fmt --all --check`; `cargo clippy -p procon-protocol -p bridge-core -p firmware-flash --all-targets -- -D warnings`; `cargo test -p procon-protocol -p bridge-core -p firmware-flash` |
| `golden-drift` | `ubuntu-latest` | setup-python 3.12; `python -I app/tools/golden/gen_protocol.py`, `gen_convert.py`, `gen_stats.py`; `git diff --exit-code -- app/crates` (Python and the committed goldens agree) |
| `app-frontend` | `ubuntu-latest` | setup-node 22 with npm cache (`app/package-lock.json`); `npm ci`; `npm run typecheck`; `npm test`; `npm run build` |
| `app-windows` | `windows-latest`, `needs: [firmware-build]` | download artifact `esp32dev-firmware`; `pwsh app/scripts/stage-firmware.ps1 -From <artifact dir>`; `npm ci`; `npm run build`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace`; `npm run tauri build`; `npm run portable`; upload `app/target/release/bundle/nsis/*.exe` and the portable zip (artifact `procon-bridge-windows`, `if-no-files-found: error`) |

`src-tauri` is only compiled on Windows (it needs the built `dist/` and WebView2 headers). The Linux jobs
cover the pure crates. `dependabot.yml` gains `cargo` (`/app`) and `npm` (`/app`) entries.

## 3. Crates and versions

Versions checked on crates.io on 2026-11-30. Pin espflash exactly; its library API moves between minors.

| Crate | Version | Used in | Why / notes |
|---|---|---|---|
| `tauri` | `2` (2.13.0), feature `tray-icon` | src-tauri | Decided stack |
| `tauri-build` | `2` | src-tauri | |
| `tauri-plugin-autostart` | `2.7.0` | src-tauri | Same as Better Cam/Mic; args `["--minimized"]` |
| `tauri-plugin-single-instance` | `2.5` (2.5.5) | src-tauri | Release builds only (Better Cam pattern) |
| `serde`, `serde_json` | `1` | all | `serde_json` with feature `float_roundtrip` in test dev-deps |
| `thiserror` | `2` | crates | Error enums |
| `hidapi` | `2.6.7`, default features | bridge-core | Windows: vendored C hidapi built with MSVC (same library Python's `hidapi` wraps); Linux: `linux-static-hidraw` (needs `libudev-dev`). Optional cargo feature `hid-native` switches to hidapi's `windows-native` backend for an A/B |
| `windows` | `0.62` | bridge-core, src-tauri | Matches the user's repos. Features: `Win32_Foundation`, `Win32_Storage_FileSystem`, `Win32_System_IO`, `Win32_Devices_Communication`, `Win32_Devices_DeviceAndDriverInstallation`, `Win32_System_Threading`, `Win32_Media` (timeBeginPeriod), `Win32_UI_Shell`, `Win32_System_Com` (file dialog) |
| `serialport` | `4.10.1` | bridge-core, firmware-flash | Port enumeration with USB VID/PID on all OSes; the Linux link implementation; espflash's port type. Not used for the Windows bridge link (section 4.5) |
| `espflash` | `=4.7.0`, `default-features = false, features = ["serialport"]` | firmware-flash | Library flasher for ESP32 classic; drops the CLI deps (clap, indicatif, update check). MSRV 1.95 |
| `rtrb` | `0.4.1` | bridge-core | Wait-free SPSC rings (Better Mic uses it) |
| `triple_buffer` | `9.0.1` | bridge-core | Wait-free "latest value" from the input thread to the monitor; no allocation per publish (unlike `arc-swap`) |
| `crossbeam-channel` | `0.5.17` | bridge-core | Command channel into the supervisor (`recv_timeout` tick); not in the hot path |
| `tracing` | `0.1.44` | all | Logging facade; never called per report |
| `tracing-subscriber` | `0.3.23` (feature `tracing-log`) | src-tauri | Also captures espflash's `log` output |
| `tracing-appender` | `0.2.5` | src-tauri | Daily log file, keep 7 |
| `sha2` | `0.11` | firmware-flash; bridge-core dev | Image checksums; golden table hashes |
| `proptest` | `1.12` | dev-deps | Decoder robustness, stick LUT properties |

Workspace settings (`app/Cargo.toml`, copied from Better Cam):

```toml
[workspace]
resolver = "2"
members = ["crates/*"]          # WP5 adds "src-tauri"

[workspace.package]
version = "0.3.0"
edition = "2021"
license = "GPL-3.0-only"        # WP9 checks against LICENSE wording
rust-version = "1.95"           # espflash 4.7 MSRV

[workspace.dependencies]
procon-protocol = { path = "crates/procon-protocol" }
bridge-core = { path = "crates/bridge-core" }
firmware-flash = { path = "crates/firmware-flash" }
windows = "0.62"
hidapi = "2.6.7"
serialport = "4.10.1"
espflash = { version = "=4.7.0", default-features = false, features = ["serialport"] }
rtrb = "0.4.1"
triple_buffer = "9.0.1"
crossbeam-channel = "0.5.17"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
tracing = "0.1.44"

[profile.release]
panic = "unwind"                # threads run under catch_unwind; never "abort"
opt-level = 3
lto = "thin"
codegen-units = 1
debug = "line-tables-only"

[profile.dev]
opt-level = 2                   # dev builds keep realistic timing
```

Front-end `package.json` copies Better Cam's dependency set exactly: `@tauri-apps/api ^2`, `react ^19`,
`react-dom ^19`, `zustand ^5`; dev: `@tauri-apps/cli ^2`, `@types/react ^19`, `@types/react-dom ^19`,
`@vitejs/plugin-react ^5`, `typescript ^5`, `vite ^7`. No chart library (neither user app has one): graphs
are canvas.

## 4. Runtime architecture

### 4.1 Threads

| Thread | Priority | Owns | Job |
|---|---|---|---|
| `bridge-input` | MMCSS "Games" with `AVRT_PRIORITY_HIGH`, else `THREAD_PRIORITY_TIME_CRITICAL`; EcoQoS off | the opened `HidDevice`, the serial TX ring, the `Converter` | Blocking HID read (8 ms timeout), parse, convert, encode, one overlapped write per report; keep-alive; PING every 100 ms when measuring; drains the control ring; rumble writes to the pad; publishes the latest state and per-report samples |
| `bridge-rx` | `THREAD_PRIORITY_HIGHEST`; EcoQoS off | the serial RX side | Overlapped `ReadFile` loop, frame decoder, PONG time stamp, STATUS/STATS/LOG/RUMBLE into atomics and an event ring |
| `bridge-supervisor` | normal | `HidApi`, device lists, state machine | Commands from the shell, discovery, open/close, pairing, CONFIG apply, reconnect, flash hand-off; 30 Hz tick drains rings, builds telemetry, emits events |
| hot-plug callback | system thread | nothing | `CM_Register_Notification` callback: sends `DevicesChanged` into the supervisor channel and returns |
| `flash-worker` | normal, on demand | the COM port while flashing | espflash job, progress events |
| Tauri main + async pool | normal | window, tray | Commands become channel sends; events go out; never waits on the bridge |

The web view runs in WebView2's own processes. Nothing the page does can delay `bridge-input`.

### 4.2 Data flow

```
                         HID report (USB, 4 ms)                       USB serial 921600
 controller ──────────▶ ┌──────────────── bridge-input (MMCSS/TC) ─────────────┐ ──────────▶ ESP32
                        │ hid_read_timeout(8 ms) → parse → Converter.update     │  overlapped
                        │ → payload(now) → [PING +] INPUT → WriteFile (ring 16) │  WriteFile
                        │   ▲ InputCtl ring (rtrb)   │ LiveState (triple_buffer)│
                        │   │ settings, COMMAND,     │ ReportSample ring (rtrb) │
                        │   │ CONFIG, ping on/off    │ counters (atomics)       │
                        └───┼────────────────────────┼──────────────────────────┘
                            │                        │        ┌──── bridge-rx (HIGHEST) ◀── STATUS/STATS/LOG/
                            │                        │        │ ReadFile → decoder              RUMBLE/PONG
                            │                        │        │ → LinkShared atomics (status, motors, last_rx)
                            │                        │        │ → PingTable (64 atomic slots) → RTT
                            │                        │        │ → RxEvent ring (rtrb)
                            │                        ▼        ▼
                        ┌───┴──────────── bridge-supervisor (normal, 30 Hz tick) ──────────────┐
                        │ state machine · discovery · pairing · CONFIG · reconnect · flash     │
                        │ telemetry: LiveFrame 30 Hz, LatencySecond 1 Hz, logs ≤ 4 Hz          │
                        └───▲───────────────────────────────────────┬──────────────────────────┘
              Command chan  │                                        │ EventSink (Arc<dyn Fn>)
                        ┌───┴────────────────── src-tauri ───────────▼─────────────┐
                        │ #[tauri::command] → bridge.send(cmd)   app.emit(event)   │
                        └───▲──────────────────────────────────────┬───────────────┘
                     invoke │                                       │ listen
                        ┌───┴──────────── WebView2 (React, zustand) ▼───────────────┐
                        └────────────────────────────────────────────────────────────┘
```

Rumble path: `bridge-rx` decodes RUMBLE into motor values (`AtomicU32`, 2×u8), forces them to 0 on any
STATUS other than 4; `bridge-input` reads the atomic each loop and writes the pad's output report when the
target changes or every 250 ms while non-zero, at most once per 10 ms, and stops after 3 s of ESP32
silence (Python `RUMBLE_REFRESH`, `ESP_SILENCE_LIMIT`). Never for a `NO_RUMBLE` device or a Bluetooth pad.

### 4.3 Hot-path rules (`bridge-input` and `bridge-rx`)

1. No heap allocation after setup. Frames are fixed arrays (`[u8; 50]` INPUT, `[u8; 59]` PING+INPUT,
   `[u8; 8]` CONFIG); the resampler is a fixed-capacity ring (128 samples); LOG text travels as
   `[u8; 255]` + length. Enforced by a test with a counting global allocator (section 12).
2. No lock shared with the supervisor or the UI. Only atomics, `rtrb` rings, `triple_buffer`. The PING
   table is 64 slots of `(AtomicU32 token, AtomicU64 time bits)` indexed by `token % 64` (replaces
   Python's dict + lock; overwrite is the eviction).
3. No logging, formatting or event emission per report. Counters only. State changes go to the
   supervisor through a ring; the supervisor logs.
4. No sleeps, no polling. The input thread blocks only in `hid_read_timeout` with a timeout > 0 (never 0,
   the device stays in blocking mode), or, with no pad open, in `park_timeout(50 ms)` waiting for a pad
   hand-off or a control frame.
5. One INPUT per HID report, written at once. A due PING goes in the same write, in front
   (PROTOCOL.md).
6. Time is `f64` seconds from one `Instant` epoch (QPC on Windows), read twice per report (arrival,
   after the write returned). The same `f64` values drive the IMU code, so the maths matches Python.
7. Control input is popped at the top of each loop iteration (`rtrb` non-blocking pop, a few ns).
   `bridge-input` lives while the bridge is running. The supervisor opens and sets up the pad and the
   link on its own thread and hands them over through the `Handoff` ring (section 6). With a pad and no
   link the loop still parses, converts and publishes the live state (live view without an ESP32) and
   writes nothing, like Python's `NullLink`; with a link and no pad it parks and only writes control
   frames.
8. Thread bodies run under `catch_unwind`; a panic stops the bridge with an error state, never the app.
9. No Tauri types in `bridge-core`.

Input loop (sketch, the shape of Python `Bridge._pump`):

```rust
loop {
    if stop.load(Relaxed) { break }
    while let Ok(ctl) = ctl_rx.pop() { apply(ctl) }          // settings, COMMAND/CONFIG frames, ping on/off
    if link.error() { return Err(LinkLost) }
    let n = hid.read(&mut buf, KEEPALIVE_MS)?;                // 8 ms; Err => PadLost
    let t0 = clock.now();
    if n > 0 {
        match parse(&buf[..n]) {
            None => { unparsed += 1; continue }
            Some(st) => {
                conv.update(&st, t0);
                let due = ping_on && t0 >= next_ping;
                send_input(conv.payload(t0), due)?;           // one overlapped write
                samples.push(ReportSample { interval: t0 - prev, proc: clock.now() - t0 });
                live.write(LiveState::from(&st, &conv, &buf[..n]));
                prev = t0; if due { next_ping = t0 + 0.1 }
            }
        }
    } else if conv.has_state() {
        let due = ping_on && t0 >= next_ping;
        send_input(conv.payload(t0), due)?; keepalives += 1;  // keep-alive after 8 ms of silence
        if due { next_ping = t0 + 0.1 }
    }
    rumble.step(t0, &link, &mut hid);                         // only for pads with motors, over USB
}
```

### 4.4 Latency budget (pad report to bytes on the wire)

| Stage | Python (`pc/`) | Rust target | Basis |
|---|---|---|---|
| Report arrives → `hid_read_timeout` returns | not measured separately; the GIL can hold the input thread up to the 0.5 ms switch interval when RX or reporter code runs | ≤ 0.05 ms typical | No GIL; same C hidapi wait on an overlapped read; higher thread class |
| Parse + convert + encode | inside the 0.031 ms avg (`--no-serial`) | ≤ 0.005 ms | Native code, table driven, no allocation |
| Submit `WriteFile` (overlapped, returns pending) | not inside the measured figure | ≤ 0.02 ms | Same call pyserial makes with `write_timeout=0` |
| **PC total, read returned → write returned** | 0.03 to 0.07 ms (avg 0.031, p99 0.062, max 0.158 without `WriteFile`) | **avg ≤ 0.03 ms, p99 ≤ 0.06 ms, max ≤ 0.20 ms with `WriteFile`** | Acceptance target, measured with `headless` (WP4, WP10) |
| Serial wire time, 50 bytes | 0.54 ms computed | 0.54 ms | Physics (921600 8N1) |
| PING/PONG RTT | 1.2 ms measured | ≤ 1.2 ms + 0.05 ms on the same PC and board | USB-serial stack is the same; RX wake has no GIL |
| ESP32 wait, enqueue, Bluetooth | unchanged | unchanged | Firmware |

The app adds no stage. The PING costs 9 bytes (0.1 ms of wire time) in front of one INPUT every 100 ms,
the same as Python `--latency`. To keep that cost off when nobody looks, PING runs only while the window is
visible or the setting "keep measuring in the background" is on (default off). PC timing samples are
always recorded (a ring push).

### 4.5 Serial link on Windows

`serialport` 4.10.1 opens COM ports without `FILE_FLAG_OVERLAPPED` and its `try_clone` duplicates the
same handle. Synchronous I/O on one file object is serialised: while the RX thread waits in `ReadFile`
(up to its timeout), a `WriteFile` from the input thread waits behind it. That could hold an INPUT for the
whole read timeout. So `bridge-core::link::win` implements its own port:

- `CreateFileW("\\\\.\\COMn", GENERIC_READ | GENERIC_WRITE, share 0, OPEN_EXISTING, FILE_FLAG_OVERLAPPED)`.
  Share 0 = exclusive; `ERROR_ACCESS_DENIED` maps to `PortBusy`.
- DCB: 921600, 8N1, no flow control, `fDtrControl = DTR_CONTROL_DISABLE`, `fRtsControl =
  RTS_CONTROL_DISABLE`, `fBinary = 1`, no error char. Same as pyserial with `dtr=False, rts=False`, which
  does not reset the board. `SetupComm(4096, 4096)`, `PurgeComm` RX/TX on open.
- `COMMTIMEOUTS`: `ReadIntervalTimeout = MAXDWORD`, `ReadTotalTimeoutMultiplier = MAXDWORD`,
  `ReadTotalTimeoutConstant = 50`: a read returns as soon as one byte is there, or after 50 ms with 0
  (so the decoder's 50 ms stale-frame rule runs). Write timeouts 0.
- TX (owned by `bridge-input`): 16 slots, each `{OVERLAPPED, event, [u8; 64], len, pending}`. A write
  copies the frame into the next slot and calls `WriteFile`; `ERROR_IO_PENDING` is success. Before a slot
  is reused, `GetOverlappedResult(.., FALSE)` reaps it; a short or zero completion counts in
  `bad_writes` (Python `WRITE FAILS`); a slot still pending after 16 more writes means the driver is
  stuck: count it and return `LinkLost` after 64 consecutive stuck slots. The buffer lives in the slot,
  so a pending write never sees its memory freed (Python kept 16 frames referenced for the same reason).
- RX (owned by `bridge-rx`): its own `OVERLAPPED` + event; `ReadFile` into `[u8; 512]`, wait on the
  event, `GetOverlappedResult`. Close calls `CancelIoEx` so the RX thread wakes and exits.
- Errors (`ERROR_DEVICE_REMOVED`, `ERROR_BAD_COMMAND`, `ERROR_OPERATION_ABORTED` when not closing) set
  `LinkShared.error`; the input thread raises `LinkLost` on its next iteration.

`link::unix` wraps `serialport::TTYPort` (`try_clone`; reads and writes on a tty fd do not serialise) so
the crate builds and its link tests run on Linux. `testkit::FakeSerial` captures writes and scripts ESP32
replies. All three implement:

```rust
pub trait FrameWriter: Send { fn write(&mut self, bytes: &[u8]) -> Result<(), LinkLost>; }
pub trait ByteReader: Send { fn read(&mut self, buf: &mut [u8]) -> Result<usize, LinkLost>; } // 0 = timeout
pub fn open_link(port: &str) -> Result<(Box<dyn FrameWriter>, Box<dyn ByteReader>, LinkCloser), OpenError>;
```

### 4.6 Windows tuning (`bridge-core::sys::win`)

Applied when the bridge starts, undone when it stops (Python applied the first four for the process
lifetime of a CLI):

1. `timeBeginPeriod(1)` / `timeEndPeriod(1)`. The 8 ms keep-alive is a `WaitForSingleObject` timeout inside
   hidapi, quantised by the timer resolution (15.6 ms without it).
2. `SetProcessInformation(ProcessPowerThrottling, {ControlMask: EXECUTION_SPEED | IGNORE_TIMER_RESOLUTION,
   StateMask: 0})`. Windows 11 ignores `timeBeginPeriod` for a process whose windows are hidden, which is
   the normal state of a tray app, unless the process opts out; this also keeps EcoQoS away.
3. `SetPriorityClass(HIGH_PRIORITY_CLASS)` while running, `NORMAL_PRIORITY_CLASS` after.
4. Input thread: `AvSetMmThreadCharacteristicsW("Games")` + `AvSetMmThreadPriority(AVRT_PRIORITY_HIGH)`;
   if MMCSS fails, `SetThreadPriority(THREAD_PRIORITY_TIME_CRITICAL)`. `SetThreadInformation(
   ThreadPowerThrottling, StateMask 0)`. The applied mode is reported in the state (`priority:
   "mmcss-games-high" | "time-critical" | "normal"`), like Python's `priority:` line.
5. RX thread: `THREAD_PRIORITY_HIGHEST` + power throttling off.

`headless --priority mmcss|tc|normal` lets WP10 compare p99/max PC time under load. MMCSS stays the
default only if it is not worse than TIME_CRITICAL; otherwise WP10 flips the default (one constant).

## 5. Port plan (Python → Rust)

### 5.1 Module mapping

| Python | Rust | Notes |
|---|---|---|
| `protocol.py` constants, `crc8`, `_make_crc_table` | `procon-protocol::{consts, crc}` | Table built by a `const fn`; check value `crc8(b"123456789") == 0xF4` and equality with the bitwise CRC |
| `encode_frame`, `encode_input`, `encode_ping`, `config_payload`, `encode_config` | `procon-protocol::frame` | Write into caller arrays; `encode_input(&[u8; 45]) -> [u8; 50]` with the precomputed CRC state after type+len |
| `FrameDecoder` | `procon-protocol::decoder::FrameDecoder` | Fixed 1024-byte buffer; `feed(&mut self, data: &[u8], now: f64, on_frame: impl FnMut(u8, &[u8]))`; same resync, lone `A5` kept across feeds, bad-CRC skip-one, stale partial frame after 50 ms, "valid frame inside a bogus long header" rule, `dropped_bytes` |
| `pack_stick`, `pack_input`, `pack_imu` | `procon-protocol::input` | `pack_imu(&[[i16; 6]; 3]) -> [u8; 36]` LE, oldest first |
| `Stats`, `parse_stats`, `parse_pong`, `parse_status`, `STATUS_NAMES` | `procon-protocol::stats` | `Stats { accepted, refused, …, eff_gap_ms }`, `sniff_ms()`, `backed_off()`; length checks return `Err` |
| `CONFIG_KEYS`, `CFG_*` | `procon-protocol::config::CONFIG_KEYS: &[ConfigKeyDef]` | Data-driven table (section 7.2) |
| `parsers.py` | `bridge-core::parse` | `PadState` (`Copy`), `parse_dualsense`, `parse_ds4`, `parse_report`, `is_bluetooth_report`, `guess_format`, `ImuCalibration`, `parse_calibration`, `build_rumble_report` (into `[u8; 63]` / `[u8; 32]`), `KNOWN_DEVICES`, `NO_RUMBLE`, timestamp units |
| `convert.py` buttons and sticks | `bridge-core::convert` | `map_buttons`, `AXIS_F: [f64; 256]`, `stick_to_switch`, `to12`, `s16`, `Layout` |
| `ImuConverter`, `ImuResampler`, `ImuClock`, `NEUTRAL_IMU` | `bridge-core::imu` | Fixed-capacity resampler ring (128); same constants |
| `Converter` | `bridge-core::convert::Converter` | `update(&PadState, arrival)`, `payload(now) -> [u8; 45]`, cached 9-byte head, repeat filter, `stalled()` for the UI |
| rumble decode | `bridge-core::rumble` | `amp_from_code`, `decode_actuator`, `decode_rumble`, `rumble_to_motors` |
| `latency.py` | `bridge-core::stats` | `Window`, `summarize` (population sd, p99 index `min(n-1, floor(n*0.99))` on a sorted copy, only for summaries), `estimate_ms`, `format_gap`, `format_line`, `format_summary`, `header`; text output identical to Python so app reports paste into `docs/LATENCY.md` tables |
| `bridge.py` `PadSource` | `bridge-core::hid` | `find_pads`, open, `_setup` (calibration choice by layout and bus, report peeking for unknown layout or bus, notes), `read`, `set_rumble` |
| `SerialLink`, `NullLink` | `bridge-core::link` + `rx` | Section 4.5; `NullLink` becomes `link::Null` for `headless --no-serial` |
| `Bridge.run`, `_wait_pad`, `_wait_link`, `_pair`, `_apply_config`, `_wait_first_status` | `bridge-core::supervisor` + `pairing` | Non-blocking state machine with the same timeouts (section 7) |
| `Bridge._pump` | `bridge-core::pump` | Section 4.3 |
| `tune_windows`, `set_thread_priority` | `bridge-core::sys::win` | Section 4.6 |
| `find_pads`, `_is_esp_port`, `autopick_port`, `list_devices`, `parse_vidpid` | `bridge-core::discovery` | Section 7.4 |
| `parse_set` | `bridge-core::settings` validation | Same names and ranges, same error texts where they make sense in the UI |
| `_raw_loop` (`--raw`) | Live view "Raw report" expander | Last report hex + changed bytes, 4 Hz |

### 5.2 Numerical details that must stay identical

- Rounding: Python `round()` is round-half-to-even. Use `f64::round_ties_even()` everywhere Python rounds
  (`_to12`, `_s16`, resampler interpolation, `rumble_to_motors`, latency summaries). `f64::round` would
  differ at every exact .5.
- Python `%` on ints is non-negative: `ImuClock` tick delta uses `i64::rem_euclid(wrap)`.
- Keep the operation order of `ImuConverter.convert` exactly (`-(raw - bias) * scale`, then
  `x*cos - z*sin`, `x*sin + z*cos`), the folded scales `dps_per_lsb * 13371/936` and `g_per_lsb * 4096`,
  and the saturation to i16.
- Tilt constants: `_SIN_T` and `_COS_T` are exported by `gen_convert.py` as IEEE-754 bit patterns and
  used through `f64::from_bits`, with a test that `sin/cos(9.67f64.to_radians())` equal them on the CI
  platform. This removes any libm difference.
- Stick: `AXIS_F[v] = (v-128)/127` for v ≥ 128 else `(v-128)/128`; y negated; deadzone 0 clamps to the
  unit circle with `1/sqrt(m2)` when `m2 > 1`; `to12 = clamp(round_ties_even(2048 + n*1792), 0, 4095)`
  (extremes 256 and 3840). Deadzone > 0 uses `hypot`; Python's `math.hypot` is not the C `hypot`, so the
  golden check allows ±1 count there (exact for deadzone 0, where `sqrt` is correctly rounded).
- Timestamp units `1e-6/3` (DualSense, wrap 2^32) and `16e-6/3` (DS4, wrap 2^16), computed as Python does.
- `ImuClock`: `MAX_STEP 0.1`, `MAX_LAG 0.5`, `RATE_WINDOW 128`, `RATE_LIMITS (0.8, 1.25)`, bad rule
  `bad >= 4 && bad*8 > good`, alias rule `gap > wrap*unit/2`, anchor follows the window minimum both ways.
- Resampler: period 0.005, stall 0.02 (from the last arrival), history 0.05, newest wins on equal time,
  window end never moves back, stalled window has gyro 0 in all 3 samples and keeps accel, neutral
  `(-688, 0, 4038, 0, 0, 0)`.
- Converter repeat rule: same timestamp and same gyro and accel as the previous report → not a new
  sample (Scuf Omega receiver repeats while the pad is off); reports without a timestamp are never
  dropped.
- Calibration: same plausibility limits (bias ≤ 1024, scale within ±50 % of nominal), DS4 Bluetooth
  ordering, fallback to nominal.
- Rumble amplitudes: same 16-entry table and `2^(code/16)/17`, `2^(code/32)/8.7` formulas, clip at 1.0.
- Keep-alive 8 ms, PING 100 ms, ping cap 64, stale frame 50 ms, pairing 10 s + 10 s with 0.5 s resend,
  CONFIG reply wait 1.5 s, rumble refresh 0.25 s, ESP32 silence 3 s.

### 5.3 Golden vectors

Generators in `app/tools/golden/` import the real `pc/` modules (`sys.path.insert(0, "<repo>/pc")`, run
with `python -I`, no third-party packages needed: `protocol`, `parsers`, `convert`, `latency` only use the
standard library). Output is committed JSON under each crate's `tests/golden/`. Floats that feed
computations (times, constants) are stored as IEEE-754 bit patterns (u64 integers), byte strings as hex.
Each generator has `--check` (exit 1 and a diff summary when the committed file differs).

| File | Content | Rust check |
|---|---|---|
| `procon-protocol/tests/golden/protocol.json` | CRC table; frames for fixed payloads of every type; INPUT/PING/CONFIG encodings; decoder streams (seeded random garbage, split points, bad CRCs, stale gaps with times) → expected frames and `dropped_bytes`; STATS/PONG parses | Exact |
| `bridge-core/tests/golden/convert.json` | `_SIN_T`, `_COS_T` bits; SHA-256 of the full 65536-entry stick table (deadzone 0, 6 bytes per entry `x_lo x_hi y_lo y_hi` as u16 LE) plus 512 spot entries; 2000 seeded random stick points for deadzones 0.05, 0.1, 0.25; `map_buttons` for seeded random states × 2 layouts × thresholds {0, 30, 255}; calibration parses (valid, DS4 BT, short, implausible) | Exact; deadzone > 0 within ±1 count |
| `bridge-core/tests/golden/imu.json` | Replay traces: lists of `{arrival_bits, report_hex}` and `{payload_at_bits, expect_hex}` through `Converter` for: steady 250 Hz DualSense with timestamps; bursts after a stall; DS4 counter wrap; 30 s drift at +30 and -30 ppm; pad off with byte-identical repeats; constant timestamp with moving IMU; no timestamp (DS4 short); a calibrated device | Byte-identical 45-byte payloads |
| `bridge-core/tests/golden/rumble.json` | `amp_from_code` for 0..127 (bits), `decode_actuator` over a grid of bytes 1 and 2/3, `rumble_to_motors` for 500 seeded payloads | Exact |
| `bridge-core/tests/golden/stats.json` | `summarize`, `estimate_ms`, `format_line`, `format_summary` for synthetic windows with and without STATS, back-off, bad writes | Exact strings |

The `golden-drift` CI job regenerates and diffs. A Python behaviour change without regenerated goldens
fails CI; a Rust change that disagrees fails `cargo test`.

### 5.4 Python tests → Rust tests

| Python file | Rust destination | Port |
|---|---|---|
| `test_protocol.py` (19) | `procon-protocol` unit tests | All 19, same names in snake_case |
| `test_convert.py` (50, parametrised over layout/bus) | `bridge-core` `parse`, `convert`, `imu`, `rumble` unit tests | All 50; `@parametrize` becomes loops; `test_pad_clock_drift_never_stalls_the_imu_window` runs the full 1200 s in release, 120 s in debug |
| `test_latency.py` (15) | `bridge-core::stats` tests | 12 format/summary/window tests; the 3 `LatencyReporter` thread tests become supervisor telemetry tests (1 Hz windows, summary once, stop before summary) |
| `test_bridge.py` (59) | `bridge-core/tests/{pump,hid,link,supervisor}.rs` | Pump (8), pad setup/calibration/bus (7), Omega (6), rumble stop (2), pairing (6), CONFIG/set-only (7 → supervisor CONFIG apply), dispatch (5), ping table (5 → atomic table tests), write accounting (3 → slot ring tests), RX from a real byte stream (1). Not ported, with reason: `test_tune_windows_sets_a_half_millisecond_gil_switch_interval` (no GIL), `test_main_rejects_contradicting_flags`, `test_bad_set_value_is_a_command_line_error`, `test_set_option_is_repeatable_and_ordered` (no CLI flags; replaced by settings validation tests), `test_list_shows_...` (replaced by discovery tests) |

Fakes in `bridge-core::testkit` (feature `test-support`, Better Cam's `test-support` pattern):
`VirtualClock` (same semantics as Python `Clock`), `FakeHid` (hidapi 0.15 read semantics on the virtual
clock, exactly as `pc/tests/test_bridge.py::FakeHid`, including `read(n, 0)` blocking behaviour, feature
reports, unplug at `end`), report builders ported from `pc/tests/reports.py`, `FakeSerial` + `FakeEsp`
(answers COMMAND 0x02 with STATUS, COMMAND 0x01 by moving to state 1, PING with PONG, CONFIG with
`cfg k=v` LOG, scripted drops).

## 6. Hand-off contracts inside `bridge-core`

```rust
// io.rs: shared by pump, link, supervisor (WP2 creates it; WP3/WP4 implement)
pub trait Clock: Send + Sync { fn now(&self) -> f64; }               // seconds since the bridge epoch

pub trait HidPort: Send {
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, PadLost>; // 0 = timeout; timeout_ms > 0
    fn write(&mut self, report: &[u8]) -> Result<usize, PadLost>;
    fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, PadLost>;   // buf[0] = report id
}

pub struct LinkShared {             // written by bridge-rx, read by bridge-input and the supervisor
    pub status: AtomicU32,          // state | leds << 8 | (count & 0xffff) << 16
    pub motors: AtomicU32,          // large | small << 8
    pub last_rx_bits: AtomicU64,    // f64 bits
    pub error: AtomicBool,
    pub cfg_replies: AtomicU32,
    pub pings: PingTable,           // 64 × (AtomicU32 token, AtomicU64 sent_bits)
}

pub enum InputCtl {                 // supervisor → bridge-input (rtrb, capacity 64)
    Conv(ConvSettings),             // layout, deadzone, trigger_threshold, rumble on/off
    Frame { len: u8, bytes: [u8; 16] }, // COMMAND / CONFIG, written as-is
    Ping(bool),
    Stop,
}

pub enum Handoff {                  // supervisor → bridge-input (rtrb, capacity 4); boxes are built by the supervisor
    Pad(Box<dyn HidPort>, PadSetup),     // opened and set up (calibration, layout, bus) off the hot thread
    Link(Box<dyn FrameWriter>),
    DropPad, DropLink,
}

pub struct ReportSample { pub interval: f64, pub proc: f64 }   // bridge-input → supervisor (rtrb, 4096)

pub enum RxEvent {                  // bridge-rx → supervisor (rtrb, 256)
    Rtt(f64), Status { state: u8, leds: u8 }, Stats(Stats), Log { len: u8, text: [u8; 255] },
    Rumble([u8; 8]), BadStatsLen(u8), Boot { version_len: u8, version: [u8; 16] },
}

pub struct LiveState {              // bridge-input → supervisor (triple_buffer), written every report
    pub pad: PadState, pub head: [u8; 9], pub imu_newest: [i16; 6], pub stalled: bool,
    pub raw_len: u8, pub raw: [u8; 80], pub reports: u64,
}
```

Public API used by `src-tauri` (sketch):

```rust
pub struct Bridge { /* channel, shared state, join handles */ }
impl Bridge {
    pub fn spawn(settings: Settings, sink: Arc<dyn Fn(BridgeEvent) + Send + Sync>,
                 flasher: Option<Arc<dyn FlashRunner>>) -> Bridge;
    pub fn send(&self, cmd: Command);                 // never blocks
    pub fn state(&self) -> BridgeState;               // last published state (clone)
    pub fn latency_summary(&self) -> Vec<String>;     // format_summary since start or reset
    pub fn shutdown(self);                            // stop threads, zero rumble, close ports
}
pub enum Command {
    Start, Stop, Pair, RequestStatus, ApplySettings(Settings), ResetEspConfig,
    SelectPort(Option<String>), SelectPad(Option<String>), DevicesChanged,
    UiVisible(bool), ResetLatency, Flash(FlashJob), Shutdown,
}
pub enum BridgeEvent { State(BridgeState), Live(LiveFrame), Latency(LatencySecond), Log(Vec<LogLine>), Flash(FlashProgress) }
pub trait FlashRunner: Send + Sync {             // implemented by firmware-flash
    fn flash(&self, port: &PortInfo, job: &FlashJob, progress: &mut dyn FnMut(FlashProgress)) -> Result<(), FlashError>;
}
```

## 7. Bridge behaviour

### 7.1 Supervisor state machine

`running` is the user's wish (Start/Stop, saved as `auto_start_bridge`). When running, the supervisor
keeps both devices acquired as soon as they are present, independently:

```
            Start                      ESP32 port found & opened          first STATUS
 Stopped ─────────▶ Searching ────────────────────────────────▶ LinkOpen ──────────────▶ LinkReady
    ▲                  ▲  │ no port / busy / no firmware answer                 │  (CONFIG sent once per
    │ Stop             │  └──── retry 2 s (or on hot-plug) ◀───────── LinkLost ──┘   link, pairing if asked)
    │                  │
    │            pad found & set up ──▶ PadReady ── both ready ──▶ Streaming (INPUT flows)
    │                                     ▲  PadLost ──▶ pad Searching (link stays)
    └── Flash: stop input + rx, close port ──▶ Flashing ──▶ reopen ──▶ LinkOpen
```

- The link opens even without a pad, so status, pairing and settings work; INPUT starts when both are
  there (the firmware reports neutral after 100 ms without INPUT).
- Stop releases the pad and the COM port (other tools can use them).
- `LinkReady` = first STATUS within 10 s of opening, asking with COMMAND 0x02 every 500 ms (Python
  `_wait_first_status`). No STATUS → error `NoFirmwareAnswer` ("a USB-serial chip answers, but no bridge
  firmware: flash it?"), retry every 5 s.
- CONFIG on link ready: send every ESP32 key the user has set (not the unset ones), then wait up to 1.5 s
  for the `cfg` LOG replies; record per key `applied | rejected | no reply` (older firmware). Also sent at
  once when the user changes a value while the link is up.
- A STATS frame of a length other than 26 sets `firmware_outdated` (one log line, banner with a Flash
  button), never an error.
- STATUS state ≠ 4 → motors 0 (in `bridge-rx`).
- Reconnects need no user action: `PadLost` → pad search (hot-plug or 1 s poll while missing);
  `LinkLost` → link search.
- Sleep/resume: devices re-enumerate, the threads see errors and the same paths recover.

### 7.2 CONFIG schema and settings

The key table lives in `procon-protocol` so a firmware key added later is one row, and the UI renders from
it (`get_config_schema`):

```rust
pub struct ConfigKeyDef {
    pub id: u8, pub name: &'static str, pub min: u16, pub max: u16,
    pub label: &'static str, pub help: &'static str,
    pub options: &'static [(u16, &'static str)],      // empty = numeric
    pub applies: Applies,                             // Immediately | NextConnection | ImmediatelyIfPossible
}
pub const CONFIG_KEYS: &[ConfigKeyDef] = &[
    // 0x01 gap 1..100 ms; 0x02 mode {0 "Fixed cadence", 1 "On arrival"}; 0x03 gyro {0 "Off", 1 "Above 15 ms", 2 "Always"};
    // 0x04 sniff {0 "Off (lowest latency)", 1 "On (power saving)", 2 "Auto"}
];
pub const CFG_RESET: u8 = 0xFF;
```

"Bluetooth power saving" in the UI (the schema's label is "Power saving") is key 0x04 (sniff: Off 0, On 1, Auto 2, shown as Off / Auto / On; the board's own default is Auto since firmware 0.5.1, a 0.5.0 board reports 0 and refuses 2: the group says so). The firmware defaults are not copied into the app:
an unset key means "whatever the firmware's `config.h` says", so the other agent's new defaults apply
without an app change. The UI shows the firmware's current value from STATS (offsets 16..22, and the
effective gap at 24) when connected. The app's Connection profiles keep this: Lowest latency is "no key set" and
Battery saver is "only `sniff: 1` set", so neither writes a firmware default into `settings.json`; the numbers
`ui/profile.ts` holds (6 / 1 / 2 / 0) only fill in a value in force before the board has reported its own, and are never sent.

`Settings` (Rust, serde, `#[serde(default)]`, validated and clamped on load and on every change):

```rust
pub struct Settings {
    pub version: u32,                                  // 1
    pub mapping: Mapping { layout: Layout /* positional | label */, deadzone: f64 /* 0 ≤ d < 0.9 */,
                           trigger_threshold: u8 /* 1..255, default 30; 0 is refused */, rumble: bool /* default true */ },
    pub esp: BTreeMap<String, u16>,                    // key name → value; absent = firmware default
    pub devices: Devices { port: Option<String> /* None = auto */, pad: Option<String> /* HID path, None = auto */,
                           vidpid: Option<(u16, u16)>, format: Option<Format>, last_port: Option<PortId> },
    pub app: AppPrefs { auto_start_bridge: bool /* true */, close_to_tray: bool /* true */,
                        measure_in_background: bool /* false */, autostart_defaulted: bool /* false */ },
}
```

Stored by `src-tauri` as `settings.json` in `app.path().app_config_dir()`
(`%APPDATA%\dev.proconbridge.app\`), written atomically (temp file + rename), loaded before the bridge
spawns. Unknown fields are dropped; invalid values fall back to defaults and are logged (Better Cam's
`normalize*` approach). UI-only preferences (selected section, graph span) stay in `localStorage`
(`procon-bridge`), Better Cam style.

"Launch on Windows startup" follows Better Cam: applied on first run once (`autostart_defaulted`), after
that the OS entry is the truth (`get_autostart`).

### 7.3 Pairing

Port of Python `_pair`, non-blocking, started by `Command::Pair` (the UI confirms first: it forgets the
stored Switch):

1. If the link is not ready, start/wait for it (first STATUS ≤ 10 s, COMMAND 0x02 every 500 ms).
2. Remember the STATUS count, send COMMAND 0x01 every 500 ms until a STATUS received after it shows
   state 1, at most 10 s.
3. Pairing sub-state in `BridgeState.pairing`: `asking` → `discoverable` ("On the Switch 2 open
   Controllers › Change Grip/Order, then press L + R") → follows STATUS 2/3/4 → `done` at 4 with the
   player LEDs. Timeouts give `failed` with the Python messages (no STATUS / never entered pairing, last
   state).

### 7.4 Device discovery and hot-plug

Controller (`discovery::find_pads`):

- Enumerate HID; keep known VID:PIDs (`054C:0CE6` DualSense, `054C:0DF2` Edge, `054C:05C4`/`054C:09CC`
  DS4, `054C:0BA0` DS4 adapter, `1B1C:3A29` Scuf Omega receiver PS5 mode), skip vendor usage pages
  (≥ 0xFF00), gamepad usage (page 1, usage 4/5) first. With a VID:PID override, only that ID, all
  interfaces.
- Bus from `DeviceInfo::bus_type()` (USB/Bluetooth); unknown → guess from report IDs as Python does.
- `1B1C:3A2A` (Omega receiver in PC mode) is not opened; it sets the hint "The SCUF receiver is in PC
  mode: switch it to PS5 mode for gyro."
- Several pads: the saved `devices.pad` path if present, else the first; the UI lists the others.

ESP32 (`discovery::find_esp_ports`):

- `serialport::available_ports()`; candidates by USB VID:PID `10C4:EA60` (CP210x), `1A86:7523`,
  `1A86:55D4`, `1A86:5523` (CH340/CH9102 family) or description hints `cp210`, `ch340`, `ch341`,
  `silicon labs`, `wch` (Python `SERIAL_VIDPIDS`, `SERIAL_HINTS`).
- Choice: explicit `devices.port`; else the saved `last_port` (matched by VID:PID + USB serial number,
  then by name); else exactly one candidate; else the UI asks.
- Confirmed as bridge firmware only after a valid STATUS frame (`LinkReady`).

Hot-plug: `CM_Register_Notification` on `GUID_DEVINTERFACE_HID` and `GUID_DEVINTERFACE_COMPORT`
(Better Cam's `capture/hotplug.rs` pattern: the callback only sends into the channel). An arrival can
precede usability: retry enumeration for 2 s after an event. While a device is missing the supervisor
also polls every 2 s, so a missed notification never strands it.

Conflicts:

- COM port held by another program → `PortBusy { port }`, message names typical holders (Python
  `pc/bridge.py`, PlatformIO monitor, Arduino IDE, a flasher), retry every 2 s.
- HID is opened shared (hidapi default). Steam Input or DS4Windows can read the same pad; a pad hidden by
  HidHide/DS4Windows exclusive mode shows "Windows lists the controller but it cannot be opened".
- Single instance: `tauri-plugin-single-instance` in release builds; a second launch shows the window.

## 8. Firmware flashing (`firmware-flash`)

Images:

- Bundled: the CI `firmware-build` artifact is staged by `app/scripts/stage-firmware.ps1` into
  `app/src-tauri/firmware/{bootloader.bin, partitions.bin, firmware.bin, manifest.json}` and embedded by
  `src-tauri/build.rs` with `include_bytes!` (single exe, also for the portable zip; about 1 MB). Without
  staged files the build still works and the app offers "flash from file" only.
- `manifest.json`: `{ "version": "<FW_VERSION from firmware/src/main.c>", "git": "<short sha>",
  "chip": "esp32", "flash_size": "4MB", "segments": [ {"file": "bootloader.bin", "offset": 4096,
  "sha256": "…"}, {"file": "partitions.bin", "offset": 32768, …}, {"file": "firmware.bin",
  "offset": 65536, …} ] }`. Offsets are fixed by the ESP32 classic ROM (0x1000), ESP-IDF (0x8000) and
  `partitions.csv` (`factory` at 0x10000); the stage script reads the factory offset from
  `partitions.csv` and fails if it changed without the manifest.
- From file: a PlatformIO build folder (`firmware/.pio/build/esp32dev`, the three names), or a folder
  with the three bins and a `manifest.json`, or one merged image written at 0x0. Native folder/file
  dialog (Better Cam `file_dialog.rs`).

Checks before writing: sha256 of bundled segments; bootloader starts with 0xE9; app image ≤ 0x180000;
chip reported by the ROM is `Esp32` (S2/S3/C3/C6 refused with "no Bluetooth Classic: only the original
ESP32 works"); flash ≥ 4 MB.

Job (`flash-worker` thread):

1. The supervisor stops `bridge-input` and `bridge-rx`, zeroes rumble and closes the port; it waits until
   the handle is closed (bounded 2 s), then calls `FlashRunner::flash`.
2. `serialport::new(port, 115_200).open_native()` → `Connection::new(port, usb_info,
   ResetAfterOperation::HardReset, ResetBeforeOperation::DefaultReset, 115_200)` (enum names to confirm
   against 4.7.0 docs in WP8) → `Flasher::connect(conn, use_stub = true, verify = true, skip = true,
   Some(Chip::Esp32), Some(460_800))`.
3. `write_bins_to_flash(&[Segment::new(0x1000, boot), Segment::new(0x8000, parts),
   Segment::new(0x10000, app)], &mut progress)`. `skip = true` skips segments whose MD5 already matches.
4. Optional "Erase pairing and settings": `erase_region(0x9000, 0x6000)` first (NVS). Default off: a
   normal flash keeps the paired Switch and the CONFIG values, like the PlatformIO upload of the time.
5. Hard reset, then the supervisor reopens the link; the boot LOG `procon-bridge x.y.z boot` confirms
   the version. Mismatch with the manifest → warning.
6. Progress: `FlashProgress { stage: connecting|erasing|writing|verifying|resetting|done|error,
   segment, done, total }`, mapped from espflash `ProgressCallbacks` (`init`, `update`, `verifying`,
   `finish`).
7. Failure to sync with the ROM → error with the board hint: "Hold BOOT, tap EN, release BOOT, then
   Retry." (`docs/LATENCY.md` wording). Nothing is half-written on a connect failure; a failure during
   writing leaves the board unbootable until a retry succeeds (the ROM bootloader always remains).

Firmware version shown: bundled version (manifest) and device version (last boot LOG seen this session,
else "unknown until the ESP32 restarts"). Section 13 has the open question about a version query.

## 9. Tauri shell (`src-tauri`)

Window (`tauri.conf.json`): label `main`, title "Procon Bridge", `visible: false`, 1040×700, min 820×560,
`theme: Dark`, `decorations: false`, `transparent: true`, `windowEffects: { effects: ["acrylic"] }`,
`dragDropEnabled: false`, `security.csp: null`. Bundle: NSIS, `installMode: "currentUser"` (no UAC: the
app needs no admin rights for HID, COM or flashing), `licenseFile: ../../LICENSE`, publisher NoxLoveYa,
Better Cam's postuninstall `StartupApproved\Run` cleanup in `windows/hooks.nsh`. Capabilities: Better
Cam's window permissions only.

`main.rs` (Better Cam/Mic pattern):

- Single instance (release only) → `show_main`.
- Autostart plugin with `Some(vec!["--minimized"])`; `launched_at_startup()` = args contain
  `--minimized`. A login launch stays in the tray; a manual launch shows the window.
- Setup: load settings → init logging → spawn `Bridge` with an `EventSink` that emits events → if
  `auto_start_bridge`, `Command::Start` (the page is not needed) → tray → show window unless minimized.
- Tray menu: "Show Procon Bridge", a disabled status line ("Streaming · player 1 · est 2.7 ms"), "Start
  bridge"/"Stop bridge", "Pair with a Switch…" (shows the window on the pairing card), "Quit". Left click
  shows. Tooltip and icon follow the phase, at most once per second: grey stopped, amber searching or
  waiting, teal streaming, red error (4 small icons in `icons/tray-*.png`).
- `CloseRequested`: hide when `close_to_tray` (default true; Settings › App says "Closing keeps
  the bridge running. Quit from the tray icon."), else exit. `RunEvent::Exit` → `bridge.shutdown()`
  (motors 0, ports closed, timer and priority restored). Settings are already on disk (Rust-owned), so no
  flush handshake with the page is needed.
- Window visibility (shown and not minimized, Better Cam's `report_visibility`) → `Command::UiVisible`:
  `live` events and PING stop while hidden (unless `measure_in_background`).
- Logging: `tracing` to `%LOCALAPPDATA%\dev.proconbridge.app\logs\procon-bridge.log` (daily, 7 files);
  ESP32 LOG lines go to the file and to a 500-line in-memory ring for the Log panel.

### 9.1 Commands (snake_case, `invoke`)

| Command | Args | Returns | Notes |
|---|---|---|---|
| `get_state` | | `BridgeState` | Initial state for the page |
| `start_bridge` / `stop_bridge` | | `()` | Also saves `auto_start_bridge` |
| `pair` | | `()` | Starts the link if needed |
| `request_status` | | `()` | COMMAND 0x02 |
| `get_settings` | | `Settings` | |
| `set_settings` | `settings: Settings` | `Settings` | Validated, clamped, saved, applied live; rejects with a sentence on invalid input |
| `reset_esp_config` | | `()` | CONFIG 0xFF and clears `esp` |
| `get_config_schema` | | `ConfigKeyDef[]` | Ranges and labels for the UI |
| `list_devices` | | `{ pads: PadInfo[], ports: PortInfo[] }` | |
| `select_port` / `select_pad` | `id: string \| null` | `()` | `null` = auto |
| `get_latency_summary` | | `string[]` | Python `format_summary` text, for "Copy summary" |
| `reset_latency` | | `()` | |
| `firmware_info` | | `{ bundled: FirmwareManifest \| null, device: string \| null }` | |
| `pick_firmware` | | `string \| null` | Native dialog |
| `flash_firmware` | `source: "bundled" \| { path: string }, erase_nvs: boolean` | `()` | Resolves when done; progress via events; refused while another flash runs |
| `get_autostart` / `set_autostart` | `on: boolean` | `boolean` / `()` | Better Cam pattern |
| `launched_at_startup` | | `boolean` | |
| `open_logs_folder` | | `()` | |

### 9.2 Events (kebab-case, `listen`)

| Event | Payload | Rate |
|---|---|---|
| `bridge-state` | `BridgeState` | On change only |
| `live` | `LiveFrame` | 30 Hz while the window is visible and a pad is open; none when hidden |
| `latency` | `LatencySecond` | 1 Hz while running |
| `bridge-log` | `LogLine[]` | Batched, ≤ 4 Hz |
| `flash-progress` | `FlashProgress` | ≤ 10 Hz during a flash |

### 9.3 Payload types (`src/api.ts`, snake_case like Better Cam)

```ts
export type Phase = "stopped" | "searching" | "link-open" | "ready" | "streaming" | "flashing" | "error";
export type SwitchState = 0 | 1 | 2 | 3 | 4;   // idle, pairing, connecting, handshake, streaming (STATUS byte 0)

export interface BridgeState {
  running: boolean;
  phase: Phase;
  priority: "mmcss-games-high" | "time-critical" | "normal" | null;
  controller: { name: string; vid: number; pid: number; layout: "dualsense" | "ds4"; bus: "usb" | "bluetooth";
                calibration: "device" | "nominal"; rumble: boolean } | null;
  controller_hint: string | null;          // e.g. Omega receiver in PC mode, pad hidden by HidHide
  esp: { port: string; chip: string; status: { state: SwitchState; leds: number } | null;
         firmware: string | null; firmware_outdated: boolean } | null;
  link_problem: { kind: "port-busy" | "no-firmware-answer" | "write-fails" | "lost"; message: string } | null;
  pairing: { step: "idle" | "asking" | "discoverable" | "connecting" | "done" | "failed"; message: string | null };
  config: { key: string; desired: number | null; reported: number | null; reply: "applied" | "rejected" | "no-reply" | null }[];
  eff_gap_ms: number | null;
  candidates: { pads: PadInfo[]; ports: PortInfo[] };
  error: string | null;
}

export interface LiveFrame {
  ps: { lx: number; ly: number; rx: number; ry: number; l2: number; r2: number; hat: number; buttons: number }; // bitmask, PadState order
  sw: { buttons: [number, number, number]; ls: [number, number]; rs: [number, number] };                     // Switch values sent
  imu: { accel: [number, number, number]; gyro: [number, number, number] };                                   // newest sample, Switch units
  stalled: boolean;
  pad_hz: number;
  raw: string | null;                      // hex of the last report, only while "Raw report" is open
}

export interface EspStats { accepted: number; refused: number; inputs: number; wait_avg_us: number; wait_max_us: number;
  enq_avg_us: number; enq_max_us: number; sniff_slots: number; gap_ms: number; mode: number; gyro: number;
  allow_sniff: number; eff_gap_ms: number }

export interface LatencySecond {
  t: number; pad_rate: number;
  interval_ms: { mean: number; sd: number; max: number } | null;
  pc_ms: { mean: number; max: number } | null;
  rtt_ms: { mean: number; min: number; max: number } | null;
  esp: EspStats | null; bad_writes: number; keepalives: number; est_ms: number | null;
}

export interface LogLine { t: number; source: "esp32" | "app"; text: string }
export interface FlashProgress { stage: "connecting" | "erasing" | "writing" | "verifying" | "resetting" | "done" | "error";
  segment: string | null; done: number; total: number; message: string | null }
```

## 10. Front-end

### 10.1 Layout and screens

One controller, one ESP32 board, one Switch. The window is 1040 × 700 (minimum 820 × 560) and the
live screen never scrolls the page ("B · Live stage" of the UI rework; the page's own scroll is off
and only a panel may scroll inside itself).

- **Title bar:** the logo, "Procon Bridge", a short "DualSense → Switch" summary, the **Bridge** switch
  (`role="switch"`; it replaces Start and Stop and is disabled while a flash or a chip reading holds the
  port), and the window buttons.
- **Tab bar:** Live, Latency, Firmware, Log (a `tablist`; the arrow keys move between tabs) and, at the
  right, the **Settings** button, which opens the drawer.
- **Settings drawer:** 460 px, docked at the right of the tab's panel from a 980 px window upward, so the
  live view stays visible and live beside it (`matchMedia("(max-width: 979px)")` says which). Below 980 px it
  covers the panel as a modal dialog (`aria-modal="true"`): the panel behind it is `inert`, a click on the
  scrim closes it, Tab stays inside it and Escape closes it. Docked it is not modal and Escape in it closes
  it. It opens on the search field (on the group when `openSettings(group)` asked for one, which also scrolls
  to it when the drawer is open already) and gives the focus back to the element that opened it, the
  Settings button when that is gone. It is not saved open.
- **Toast:** bottom left of the stage, and, with the drawer open, only in the room left of the drawer, so it
  never covers the footer with "Reset all" and "Done". There is no footer: the numbers of the old stats line
  live in the Latency card.
- **Pairing dialog:** "Pair a new Switch?" (Pair / Cancel; Escape cancels) over the page, wherever the
  question was asked from: the status band, the drawer, the tray. While it is open the rest of the app is
  `inert`, Tab stays inside the dialog, Escape closes only the dialog (an open drawer stays open), and the
  focus goes back to what had it. Both modal layers share `components/modal.ts` (a stack: the top one has
  Tab and Escape).

| Section | Content |
|---|---|
| Live | **Status band:** the headline of section 10.3 with its one action (problems and the standby sentence come through it; a streaming bridge says "Playing on the Switch"), the player lights (solid = low nibble of the STATUS byte, flashing = high nibble), and the chain controller → ESP32 board → Switch with a name and two short state lines each (the USB id, chip and BD address are tooltips). **Live controller card:** `PadDiagram` (buttons light up, the Switch label under each per the face-button setting; it scales to the card through its viewBox), both stick plots (raw PS position and the Switch 12-bit position, with the dead zone circle), L2/R2 bars with the press point mark, the touchpad plot (in a narrow space), the motion readout and the pad rate. **Motion** (`ui/motion.ts`, drawn by `PadDiagram`): three blue curved arrows show the pad turning, each in the direction the top of the pad goes (yaw above the touchpad, ← at a left turn; roll under the grips, → at a tilt to the right; pitch on both grips, ↑ at a tilt forward). The strength (opacity, glow) and the length of an arrow follow the rate (`sqrt` from the dead band of 8 °/s to full at 240 °/s); inside the dead band an arrow is out, so a pad at rest shows only faint dotted tracks. The rates are smoothed (70 ms) and painted by the same `requestAnimationFrame` painter as the buttons: no React render per frame. The whole drawing also leans the way the pad is held (CSS `rotateX` for pitch, `rotateY` for roll, from the gravity direction in the accelerometer, half the pad's angle, at most ±12°, smoothed over 160 ms); the **Tilt** switch in the card header turns the lean off (saved in `localStorage`, on by default) and the arrows stay. The readout under the triggers gives yaw, pitch and roll in °/s with a direction glyph (none inside the dead band); its tooltip says the numbers are the PC's sample, in Switch axes with the 9.67° mounting tilt taken out (`bridge-core/src/imu.rs`, `PROTOCOL.md` "IMU convention"), before the board's gyro speed fix, so the real rate of the pad, and whether the sensor is "calibrated by the controller" or read with "standard values" (also the line under it, outside a short or docked window). With no controller or no sensor data the arrows, the tracks and the lean are gone and the readout says "No motion data"; a stalled sensor keeps the "stalled: gyro reads 0" badge. The mock pad sways for 5 s and rests for 5 s; `__mock.world.pose = { yaw: 120, pitchAngle: 20 }` pins it. **Right column:** Latency (the estimate big, a 60 s sparkline, round trip / this PC / board), Touchpad (the "Touchpad does" choice, the finger plot, the curve and sensitivity, "Finger now: 62 % → push 44 %") and Quick settings (face buttons, stick dead zone; "All settings" opens the drawer). With the drawer docked the right column goes: the touchpad moves under the controller and the band's chain gives way to the latency number. A short window (under 640 px) drops the Quick card and draws smaller sticks |
| Latency | Ten number tiles in two rows (pad rate and interval, PC avg/max, RTT avg/min/max and 1-way, ESP32 wait avg/max, enqueue avg/max, sniff interval, gap and effective gap with the back-off warning, refused/s, bad writes, est with the "lower bound, not end-to-end" note); canvas time series over 1 or 2 min (est, RTT, PC max, ESP32 wait, refused as bars); "Copy summary" (Python summary text) and "Reset" |
| Settings | The drawer, section 10.5. Every setting of the old Mapping, Touchpad, ESP32 link and Devices cards, the Board card's override and "Detect board", and the four app preferences of the old title-bar menu are in it |
| Firmware | Board (name and where it came from, what espflash read; "Change board or detect it…" opens Settings, Hardware), Firmware (bundled version, image, on the board, chip, BD address, image table), Flash the ESP32 (bundled or from a file, "Erase pairing and settings" off by default with its confirm), flash progress with the BOOT/EN hint on a sync failure; flashing is disabled while a flash runs. Two columns, so it fits without scrolling |
| Log | Last 500 lines, filter esp32/app, Copy, Open logs folder |

### 10.2 Store

```ts
// store.ts (zustand). High-rate data in their own stores so only their components re-render.
interface State {
  bridge: BridgeState | null;            // bridge-state
  settings: Settings | null;             // get_settings / set_settings
  schema: ConfigKeyDef[];                // get_config_schema
  draft: Partial<Settings>;              // edits not yet sent; validated (ui/settingsForm.ts) before they are kept
  autostart: boolean;
  firmware: { bundled: FirmwareManifest | null; device: string | null } | null;
  flash: FlashProgress | null;
  ui: { section: "live" | "latency" | "firmware" | "log"; rawOpen: boolean; graphSpan: 60 | 120;
        drawer: boolean; advanced: boolean; groups: Partial<Record<GroupId, boolean>> };  // saved but rawOpen and drawer
  error: string | null; notice: string | null; noticeSeq: number;
  init(): Promise<void>;                  // listeners, get_state, get_settings, schema, autostart, firmware_info
  start(): Promise<void>; stop(): Promise<void>; pair(): Promise<void>;
  editSetting(path: string, value: unknown): string | null;  // the sentence of what is wrong, or null; a refused value changes nothing
  commitSettings(): Promise<boolean>;                         // false when Rust refused what was sent (its sentence is the notice)
  resetEspKey(name: string): void; resetEsp(): Promise<void>;
  flashBundled(eraseNvs: boolean): Promise<void>; flashFile(eraseNvs: boolean): Promise<void>;
  setAutostart(on: boolean): Promise<void>; resetAll(): Promise<void>; setSection(s: State["ui"]["section"]): void;
  setDrawer(open: boolean): void; openSettings(group?: GroupId): void;
  setAdvanced(on: boolean): void; setGroupOpen(id: GroupId, open: boolean): void;
}
export const useLive = create<{ live: LiveFrame | null }>(() => ({ live: null }));          // 30 Hz
export const useLatency = create<{ seconds: LatencySecond[] }>(() => ({ seconds: [] }));    // ring of 120
export const useLog = create<{ lines: LogLine[] }>(() => ({ lines: [] }));                 // ring of 500
```

Settings edits go through `ui/settingsForm.ts` (pure): parse, validate against the schema and the fixed
mapping ranges (deadzone `0 ≤ d < 0.9`, threshold `1..255`, ESP32 keys `min..max` from the schema),
then `set_settings` with a 250 ms debounce for sliders. The store calls the validator itself; no component
installs it. Rust validates again (a threshold of 0 is refused there too, and a settings file with 0 loads as
30) and its answer replaces the store copy. **Reset all…** runs its steps in order (the settings, the board's
keys, the port, the controller, the board type), stops at the first one that fails and names it in the
notice; "back to their defaults" is only said when all of them went through. The UI-only state (`ui`) is in `localStorage` (`procon-bridge`): the tab, the graph span, "Show
advanced" and the groups the person opened or closed. A part of it that is not what it should be, or a tab
of an older layout, loads as the default.

A selector must give the same value for the same state: `useStore((s) => s.firmware?.boards ?? [])` made a
new array on every read while `firmware` was null, and React stopped the Firmware tab with "Maximum update
depth exceeded". The boards come through `selectBoards` (one constant for "none").

Graphs: `components/TimeSeries.tsx` draws on a `<canvas>` with device-pixel-ratio scaling. It subscribes to
`useLatency` with `useLatency.subscribe` and redraws in `requestAnimationFrame`, without React re-renders.
Axis scaling in `ui/graph.ts` (pure, tested). Stick plots: canvas the same way from `useLive`.

### 10.3 States shown

`ui/phase.ts` (pure, tested) maps `BridgeState` to one headline, one tone and one action:

| Condition | Headline | Action |
|---|---|---|
| `running == false` | "Stopped" | Start |
| no port candidates | "No ESP32 found: plug in the board (CP2102 or CH340 USB-serial)" | — |
| `link_problem.kind == "port-busy"` | "COM5 is used by another program" + typical holders | Retry |
| `link_problem.kind == "no-firmware-answer"` | "The board answers but runs no bridge firmware" | Flash firmware |
| `esp.firmware_outdated` | "The ESP32 firmware is older than this app" | Flash firmware |
| no controller, STATUS 0 | "Standby: connect a controller to show up on the Switch" (+ hint). The firmware pages the Switch only while INPUT arrives, and the app sends INPUT only while a controller is open | — |
| no controller | "No controller: connect the SCUF receiver in PS5 mode, a DualSense or a DualShock 4" (+ hint) | — |
| STATUS 0 | "ESP32 ready, Switch not connected: press a button on the controller to reconnect" | Pair… |
| STATUS 1 / pairing | "Discoverable: on the Switch 2 open Controllers › Change Grip/Order, then press L + R" | Cancel |
| STATUS 2 | "Connecting to the Switch…" | — |
| STATUS 3 | "Handshake with the Switch…" | — |
| STATUS 4 + pad | "Streaming · player n" | Stop |
| `phase == "flashing"` | "Flashing firmware: do not unplug the board" + progress | — |
| `error` | the error sentence | Retry / Open log |

### 10.4 Files

`src/main.tsx`, `App.tsx`, `api.ts`, `store.ts`, `mock.ts` (dev-only fake backend used when the page runs
outside Tauri, so the UI can be built and reviewed without hardware), `styles.css` (the dark tokens: teal
accent `#2ee6d6`, violet `#9b8cff` for the touchpad, amber for Advanced, 14 px cards),
`components/{TitleBar, Tabs, Banners, StatusBand, LiveView, PairDialog, SettingsDrawer, Toast, Popover,
Select, Switch, ToggleRow, NumberField, Slider, Segmented, PlayerLeds, PadDiagram, StickPlot, TouchpadPlot,
CurveEditor, TriggerBar, ImuBars, RawReport, Sparkline, LatencyPanel, LatencyTiles, TimeSeries,
FirmwarePanel, LogPanel}.tsx`, `components/{modal, useMedia, describe}.ts` (the modal layers' keyboard, the
media query hook, the help line a control is described by), `components/settings/{Row, controls,
ControlsGroup, TouchpadGroup, SwitchGroup, ConnectionGroup, HardwareGroup, AppGroup}.tsx`,
`ui/{phase, live, profile, settingsCatalog, format, settingsForm, touchForm, touchCurve, graph, ring,
leds, log, flash, pad, padArt, spark}.ts` with `*.test.ts`, `store.test.ts`, `panels.test.ts`.

### 10.5 The settings drawer

Seven groups; **Advanced** ones are tagged with an amber badge and hidden until "Show advanced" is on. A
group opens and closes with its heading (a button with `aria-expanded`) and remembers it; Controls and
Touchpad start open. A search box over every setting's label, help text and old name ("gap", "sniff",
"report gap", "gyro scaling", "deadzone", "rumble"…) filters the rows and the groups (`ui/settingsCatalog.ts`,
pure, tested). While a search runs every group with a match is open, and a match that only exists in an
Advanced group says so and offers "Show advanced". Everything applies at once and is saved (the store's
debounce); the footer says "Saved as you go". **Reset all…** asks first, then sets every mapping,
touchpad, board, hardware and app setting to its default (not the Windows startup entry).

| Group | Settings (label: control) |
|---|---|
| Controls | Face buttons: By position / By letter. Stick dead zone: 0.00–0.89. Trigger press point: the slider runs over the stored byte 1–255 (step 1) and only its text says "12 %" (`aria-valuetext` too), so no value drifts; 0 is refused, because `l2 >= 0` would hold ZL / ZR with the trigger at rest, and the drawing and the trigger bars use the same `>=` as Rust. Vibration: switch (off and disabled with "no motors" on the Omega receiver) |
| Touchpad | Touchpad does: Capture button / Moves left stick / Moves right stick (the one control for `mode` and `stick`). Only while it moves a stick: Response: Straight / Gentle start / S-curve / Custom with the live curve plot, Sensitivity: 0.10×–10× |
| Touchpad fine-tune (Advanced) | Curve strength, Ignore slow slides, Max stick push, Smoothing, Glide after lift, Mix with the real stick (Add / Stronger wins), Invert up/down, Touchpad press (Capture / Press stick / Nothing), Reset touchpad settings. Only while the touchpad moves a stick |
| Switch & pairing | The Switch's state and the player lights, "Pair a new Switch…" (asks "forget the paired Switch?") or "Cancel pairing" |
| Connection (Advanced) | Connection profile, then Send interval (`gap`), Send timing (`mode`), Gyro speed fix (`gyro`), Bluetooth power saving (`sniff`), one status line of what the board did with them, "Reset the board…" (with its confirm). A key the firmware adds later is one more row from the schema |
| Hardware (Advanced) | ESP32 port, Controller, USB id override, Report format, Board type with "Detect board" (asks first while streaming), Controller diagnostics (raw report, motion sensor values) |
| App | Start with Windows, Start the bridge when the app starts, Keep running in the tray when closed, and (Advanced) Measure latency while the window is hidden |

**Connection profile** is not a setting. `ui/profile.ts` works it out from which of the four board keys
are set, never from copies of the firmware's defaults: **Lowest latency** is no key set (the board's own
defaults apply), **Battery saver** is only `sniff: 1` set, anything else is **Custom** (shown only then, and
not a choice). Picking Lowest latency removes all four `esp.<key>` entries, picking Battery saver sets
`sniff` to 1 and removes the other three, in one `set_settings`; `settings.json` has no new field. Until
the board has reported its own value for every key that is not set (not linked, no reply yet) the profile
reads "Lowest latency (assumed)", and a key the board rejected replaces the folded group's summary with a
warning. Each of the four values shows the one in force; one nobody set says "board default", one that is
set has a **Use board default** link that removes only that key (`resetEspKey`). The arrow keys of the
profile control step over Custom.

Keyboard and screen reader: each setting's help line is the `aria-describedby` of its control, a group
heading names its body with `aria-controls` only while the body is drawn, only the open tab's panel is named
by `aria-controls`, the panel is an inner `role="tabpanel"` (not the `<main>`), the three chain nodes of the
status band take the focus and carry their detail as hidden text, and only the headline of the band is a live
region (the flash progress under it is not announced at every step). A number field (Send interval) sends on
Enter, on leaving it, or when it goes away with a valid value in it, never on the way to the number.

Tests run with `npm test` → `scripts/run-tests.mjs` (esbuild bundle per `*.test.ts`, run with node, plain
`node:assert`), the same tooling Better Cam uses, without the long hand-written script line.

## 11. Logging and diagnostics

- Never per report. The supervisor logs state changes, device choices, CONFIG replies, errors and every
  ESP32 LOG line (prefixed `[esp32]`).
- The first log lines of a bridge start state the applied priority mode, timer and throttling opt-out,
  the HID backend, the port and the controller (Python's first lines, kept).
- "Copy summary" text equals Python's `--latency` summary so hardware test reports stay comparable.

## 12. Testing

### 12.1 Automated

| Layer | What | Where |
|---|---|---|
| Unit | Every ported Python test (section 5.4), plus link slot-ring, ping table, decoder property tests (proptest: frames interleaved with garbage are all recovered) | `cargo test -p procon-protocol -p bridge-core` |
| Golden | Section 5.3, byte-exact against Python | same; `golden-drift` CI job |
| Pump integration | `FakeHid` + `VirtualClock` + `FakeSerial`: one INPUT per report at 250 Hz, keep-alive after 8 ms, PING first in the same write every 100 ms, gyro 0 after a 20 ms stall, Omega never gets output reports, `LinkLost` on serial error | `bridge-core/tests/pump.rs` |
| Supervisor integration | `FakeEsp`: first STATUS wait, pairing success/timeout paths, CONFIG apply and reply counting, reconnect after `PadLost`/`LinkLost`, 24-byte STATS warning, flash hand-off with a fake `FlashRunner` | `bridge-core/tests/supervisor.rs` |
| No allocation | A test binary with a counting `#[global_allocator]` runs the pump (and the RX decode path) for 10 000 reports after a warm-up and asserts 0 allocations on those threads | `bridge-core/tests/no_alloc.rs` |
| Timing smoke | `headless --no-serial` with a fake 250 Hz pad: p99 loop time below 50 µs in release (Windows CI only, warning not failure: shared runners are noisy) | `cargo run --release --example headless -- --fake-pad --seconds 5` |
| Flash crate | Manifest parse, segment checks, offsets from `partitions.csv`, merged-image detection, progress mapping | `cargo test -p firmware-flash` |
| Front-end | `ui/*.test.ts` pure helpers, `store.test.ts` (event → store, settings validation, rings, phase mapping) | `npm test` |
| Types | `tsc --noEmit` | `npm run typecheck` |

### 12.2 Hardware runs (WP10)

`headless` reproduces Python's `--latency` lines, so the comparison is like for like:

```powershell
python pc/bridge.py --port COM5 --latency --latency-seconds 60          # Python baseline
cargo run -p bridge-core --release --example headless -- --port COM5 --seconds 60
cargo run -p bridge-core --release --example headless -- --port COM5 --seconds 60 --priority tc
```

### 12.3 Manual hardware checklist

1. Fresh install (NSIS, current user, no UAC prompt), first start shows the window; the tray icon is there.
2. Omega receiver (PS5 mode) plugged in: Controller card shows `1B1C:3A29`, DualSense layout, USB,
   nominal IMU scales, no rumble.
3. Omega in PC mode (`1B1C:3A2A`): hint to switch to PS5 mode.
4. ESP32 plugged in: port found, firmware version (after an EN tap) and STATUS shown; plugging in does not
   reset the board when the app opens the port.
5. Port held by `pio device monitor` or the Python bridge: "used by another program", recovers when freed.
6. Unflashed or foreign-firmware board: "no bridge firmware"; Flash bundled works; boot LOG version
   matches the manifest; pairing survives a normal flash; "Erase pairing and settings" forgets it.
7. Flash with a board that does not auto-reset: BOOT/EN hint, retry succeeds.
8. Pair on a Switch 2 (Change Grip/Order): states 1 → 2 → 3 → 4, player LED 1, L + R accepted.
9. Live view: every button, both sticks (extremes 256/3840), triggers vs threshold, gyro signs when
   turning left (gyro Z > 0), resting accel about (-688, 0, 4038), stall badge when the Scuf is switched off.
10. Settings: layout swap reflected on the Switch; deadzone and threshold live; each ESP32 key applied
    (`cfg` reply) and reported in STATS; reset to defaults; values survive an app restart and an ESP32 reboot.
11. Latency panel numbers within 5 % of `headless` for the same run; "Copy summary" matches the Python format.
12. Hot-plug: unplug/replug the receiver and the ESP32 during streaming, in both orders: recovers without
    a click; no motor left running.
13. Sleep/resume of the PC while streaming: recovers.
14. Close button hides to tray, streaming continues; tray Stop/Start/Quit work; Quit releases the COM port.
15. Launch on Windows startup: Run value holds `"…\procon-bridge.exe" --minimized`; after login the app is
    in the tray, the bridge streams without opening the window; the keep-alive interval measured while hidden
    is about 8 ms (not 15.6 ms).
16. Second launch focuses the running window.
17. Python `pc/bridge.py` against the same hardware still works (port free when the app is stopped).
18. 30-minute play session: no `WRITE FAILS`, no refused reports beyond the firmware's own, PC avg/p99/max
    within the section 4.4 targets.

## 13. Risks and open questions

| Risk | Effect | Mitigation |
|---|---|---|
| Custom overlapped COM code (unsafe) | Hangs or lost writes | Small module, slot-ring unit tests with a fake, `CancelIoEx` on close, hardware checklist items 4, 5, 12, 18; fallback: blocking writes through `serial2`-style concurrent handle if the ring misbehaves |
| hidapi C backend build | MSVC needed in CI and dev | windows-latest has it; `hid-native` feature as fallback |
| HID not exclusive | Steam Input / DS4Windows read or reconfigure the pad; HidHide hides it | Detected and explained (section 7.4); no exclusivity attempt |
| Timer resolution and power throttling while hidden | 15.6 ms keep-alive and slower wakes in the tray | Section 4.6 opt-outs; checklist item 15 measures it |
| MMCSS behaviour | Worse tail than TIME_CRITICAL under some loads | A/B in WP10; one-constant switch |
| espflash library API and board support | API changes between minors; CH340 boards without auto-reset; espflash MSRV 1.95 | Pin `=4.7.0`; BOOT/EN hint; `rust-version = "1.95"` |
| espflash dependency weight | +1 to 2 MB exe, longer builds | Isolated crate, CLI features off |
| Firmware changing now | New defaults or keys; maybe protocol additions | Unset keys mean firmware default; data-driven key table; STATS length guard |
| Python/Rust drift | Two implementations diverge | `golden-drift` CI job; protocol rule covers both |
| Rounding/libm differences | Off-by-one payload bytes | `round_ties_even`, `rem_euclid`, constants as bits, golden traces |
| WebView2 | Missing on some Windows 10 PCs | NSIS `webviewInstallMode` default (download bootstrapper); portable zip README states the requirement |
| Unsigned exe | SmartScreen "unknown publisher", antivirus heuristics (raises priority, opens HID and COM, flashes) | Copy Better Cam's `docs/RELEASE.md` "Unsigned installer" section; signing decided at release |
| Process HIGH class for a tray app | Other apps slightly deprioritised while streaming | Only while running; restored on stop |
| Board resets on port open (some CH340 boards) | Switch link drops at app start | Same as Python today; documented; DTR/RTS low already |

Open questions for the user:

1. **Firmware version query.** The device version is only known when the board boots while the app has
   the port. A new `COMMAND 0x03` "send version" (firmware answers with the LOG `procon-bridge x.y.z`)
   would fix that, but it is a protocol change (PROTOCOL.md, firmware, app, `pc/`). Recommendation: yes, as
   its own PR after the current firmware work; the app is designed to work without it.
2. **Product name and identifier.** Proposed "Procon Bridge", identifier `dev.proconbridge.app`, exe
   `procon-bridge.exe` (the user's `dev.<name>.app` pattern). The identifier names the settings and
   WebView2 folders, so it should not change after the first release.

## 14. Work packages

Rules for every package: work in `app/` (and only the files listed as owned); do not touch `firmware/`,
`pc/` or root docs unless listed; do not commit; run the acceptance commands from `app/` unless stated;
leave `python -m pytest pc` passing. Files marked "append" may only get the named line(s) added.

### 14.1 Order and parallelism

```
Wave 1:  WP1 workspace + protocol + golden infra      WP6 front-end scaffold + core UI (mock backend)
Wave 2:  WP2 bridge-core pure logic                   WP8 firmware-flash crate          WP7 front-end panels
Wave 3:  WP3 bridge-core input path
Wave 4:  WP4 bridge-core link + supervisor + headless
Wave 5:  WP5 Tauri shell (needs WP4, WP6, WP8)
Wave 6:  WP9 CI, docs, release scripts (needs all)
Wave 7:  WP10 hardware validation and latency A/B (manual, needs WP9 build)
```

| WP | Title | Depends on | Parallel with |
|---|---|---|---|
| WP1 | Workspace, `procon-protocol`, golden infrastructure | — | WP6 |
| WP2 | `bridge-core` pure logic: parse, convert, IMU, rumble, stats, settings | WP1 | WP8, WP7 |
| WP3 | `bridge-core` input path: HID, pump, Windows tuning, telemetry hand-off | WP2 | WP7, WP8 |
| WP4 | `bridge-core` link, RX, discovery, hot-plug, supervisor, pairing, headless | WP3 | WP7 |
| WP5 | Tauri shell | WP4, WP6, WP8 | — |
| WP6 | Front-end scaffold and core (api, store, title bar, nav, overview, live view) | — (contract in this doc) | WP1–WP4 |
| WP7 | Front-end panels (latency graphs, settings, firmware, log) | WP6 | WP2–WP4 |
| WP8 | `firmware-flash` crate + `stage-firmware.ps1` | WP1 | WP2–WP4 |
| WP9 | CI, docs, release scripts | WP1–WP8 | — |
| WP10 | Hardware validation and latency A/B | WP9 | — |

### WP1: Workspace, `procon-protocol`, golden infrastructure

Goal: the workspace exists, the protocol crate is a byte-exact port of `pc/protocol.py`, goldens are
generated from Python.

Owns: `app/Cargo.toml` (workspace, all `[workspace.dependencies]` of section 3, `members = ["crates/*"]`),
`app/Cargo.lock`, `app/.cargo/config.toml`, `app/.gitignore` (all entries of section 2.1),
`app/crates/procon-protocol/**`, `app/tools/golden/{golden_common.py, gen_protocol.py, README.md}`.

Steps: workspace files; `crc`, `frame`, `decoder`, `input`, `stats`, `config` (key table, section 7.2);
port the 19 tests of `test_protocol.py`; proptest decoder test; `gen_protocol.py` (+ `--check`);
`tests/golden.rs`.

Acceptance:

```powershell
cargo fmt --all --check                                      # exit 0
cargo clippy -p procon-protocol --all-targets -- -D warnings # exit 0, no warnings
cargo test -p procon-protocol                                # "test result: ok", ≥ 21 passed, 0 failed
python -I tools/golden/gen_protocol.py --check               # prints "protocol.json up to date", exit 0
cd ..; python -m pytest pc -q                                # 168 passed (unchanged)
```

### WP2: `bridge-core` pure logic

Goal: parse, convert, IMU, rumble and latency statistics match Python byte for byte; settings type and
validation exist; shared I/O contracts are in place for WP3/WP4.

Owns: `app/crates/bridge-core/Cargo.toml` (all deps of the crate, features `test-support`, `hid-native`),
`src/lib.rs` (declares every module of the crate; WP3/WP4 modules created as stubs with a `//! WPn`
header), `src/{io, parse, convert, imu, rumble, stats, settings}.rs`, `src/testkit/{mod, clock, reports}.rs`,
stubs for `src/{hid, pump, telemetry, rx, discovery, hotplug, supervisor, pairing}.rs`,
`src/link/{mod, win, unix, null}.rs`, `src/sys/{mod, win}.rs`, `src/testkit/{fake_hid, fake_serial}.rs`,
`tests/{golden_convert, golden_imu, golden_rumble, golden_stats}.rs`, `tests/golden/*.json` (except
protocol), `app/tools/golden/{gen_convert.py, gen_stats.py}`.

Steps: section 5.1 rows `parsers.py`, `convert.py`, `latency.py`; section 5.2 numerics; `io.rs` exactly
as section 6; `Settings` with validation and defaults (section 7.2); port the 50 `test_convert.py` and 12
`test_latency.py` tests; generators and golden tests.

Acceptance:

```powershell
cargo clippy -p bridge-core --all-targets -- -D warnings     # exit 0
cargo test -p bridge-core                                    # ok, ≥ 70 passed (ported + golden), 0 failed
python -I tools/golden/gen_convert.py --check                # "convert.json up to date" (and imu, rumble)
python -I tools/golden/gen_stats.py --check                  # "stats.json up to date"
cargo test -p bridge-core --release imu_drift                # the 1200 s drift test passes
```

### WP3: `bridge-core` input path

Goal: a pad is found, set up and pumped exactly like `PadSource` + `Bridge._pump`, with the hot-path rules
proven by tests.

Owns: `src/{hid, pump, telemetry}.rs`, `src/sys/{mod, win}.rs`, `src/testkit/fake_hid.rs`,
`tests/{pump, hid, no_alloc}.rs`.

Steps: `hid.rs` (hidapi enumerate/open, `_setup` incl. calibration choice, report peeking, notes,
`set_rumble`, `HidPort` impl); `pump.rs` (section 4.3, rumble step, `InputCtl` handling, park when no
pad); `telemetry.rs` (`LiveState` triple buffer, `ReportSample` ring, counters); `sys::win` (section 4.6,
returns the applied mode); `FakeHid` port; pump/hid tests ported from `test_bridge.py` (pump, setup, Omega,
rumble); no-alloc test.

Acceptance:

```powershell
cargo clippy -p bridge-core --all-targets -- -D warnings     # exit 0
cargo test -p bridge-core                                    # ok, 0 failed; includes pump/hid/omega tests
cargo test -p bridge-core --test no_alloc --release          # "0 allocations after warm-up", ok
```

### WP4: link, RX, discovery, hot-plug, supervisor, pairing, headless

Goal: the bridge runs end to end against fakes and real hardware; `headless` prints Python-identical
latency lines.

Owns: `src/link/{mod, win, unix, null}.rs`, `src/{rx, discovery, hotplug, supervisor, pairing}.rs`,
`src/testkit/fake_serial.rs`, `tests/{link, supervisor}.rs`, `examples/headless.rs`.

Steps: section 4.5 link (Windows overlapped ring, unix, null); RX loop with decoder, ping table, events;
discovery and hot-plug (section 7.4); supervisor state machine, CONFIG apply, pairing, reconnect, flash
hand-off with the `FlashRunner` trait (section 7); `Bridge` public API (section 6); ported pairing,
CONFIG, dispatch, ping and write-accounting tests; `headless` with `--port`, `--no-serial`, `--fake-pad`,
`--seconds`, `--priority`, `--set key=value`, `--pair`.

Acceptance:

```powershell
cargo clippy -p bridge-core --all-targets -- -D warnings     # exit 0
cargo test -p bridge-core                                    # ok, 0 failed; supervisor and link tests included
cargo run -p bridge-core --release --example headless -- --fake-pad --no-serial --seconds 5
#   prints 5 lines "[  1s] | pad 250/s ... | pc avg ... | rtt n/a | esp no STATS ... | est n/a ms" and the summary
# With hardware (if present): --port COMx --seconds 30 prints rtt and esp fields; pc avg ≤ 0.03 ms
```

### WP5: Tauri shell

Goal: the app runs from the tray, owns the bridge, persists settings, exposes the API of sections 9.1–9.3
and wires flashing.

Owns: `app/Cargo.toml` (append `"src-tauri"` to `members`), `app/src-tauri/**` (Cargo.toml, build.rs with
firmware embedding, tauri.conf.json, capabilities, icons incl. tray state icons, `windows/hooks.nsh`,
`src/{main, commands, state, settings_store, tray, logging, firmware_bundle, file_dialog}.rs`).

Steps: copy Better Cam/Mic `main.rs` structure (single instance, autostart `--minimized`, tray, close to
tray, visibility); settings store (atomic JSON); logging; `EventSink` → events; all commands; flash wiring
via `firmware-flash`; build.rs embeds staged firmware when present.

Acceptance:

```powershell
npm ci; npm run build                                        # dist/ exists (WP6)
cargo clippy --workspace --all-targets -- -D warnings        # exit 0
cargo test --workspace                                       # ok
npm run tauri build                                          # NSIS installer in target\release\bundle\nsis
# Manual: start → window + tray; close → hidden, bridge keeps running; tray Quit exits;
# second launch focuses; set_autostart(true) then
reg query HKCU\Software\Microsoft\Windows\CurrentVersion\Run  # value ends with --minimized
# launching with --minimized keeps the window hidden and the bridge starts (log shows "bridge: start")
```

### WP6: Front-end scaffold and core

Goal: the page builds and shows the overview and live view against the mock backend; the store and API
match section 9.3.

Owns: `app/package.json`, `package-lock.json`, `index.html`, `vite.config.ts` (port 1422),
`tsconfig.json` (Better Cam copy), `scripts/run-tests.mjs`, `src/{main.tsx, App.tsx, api.ts, store.ts,
mock.ts, styles.css}`, `src/store.test.ts`, components `TitleBar, NavRail, Banners, Footer, Toast,
Popover, Select, ToggleRow, Segmented, ControllerCard, EspCard, SwitchCard, PlayerLeds, PadDiagram,
StickPlot, TriggerBar, ImuBars, RawReport`, `src/ui/{phase, format, leds, ring}.ts` + tests.

Acceptance:

```powershell
npm ci                       # exit 0
npm run typecheck            # tsc --noEmit, exit 0
npm test                     # every *.test.ts passes, prints "N test files passed"
npm run build                # dist/index.html written
npm run dev                  # http://localhost:1422/?mock shows Overview with a moving mock pad (manual)
```

### WP7: Front-end panels

Goal: Latency, Settings, Firmware and Log sections complete.

Owns: components `LatencyTiles, TimeSeries, SettingsPanel, ConfigRow, DevicesPanel, NumberField, Slider,
FirmwarePanel, LogPanel`, `src/ui/{graph, settingsForm}.ts` + tests. May add section routes in
`App.tsx` (append only, the WP6 file keeps its structure).

Acceptance: same four npm commands as WP6, all exit 0; tests cover settings validation (every schema
range edge, deadzone 0.9 rejected, threshold 0 and 256 rejected) and graph scaling.

### WP8: `firmware-flash` crate and staging script

Goal: flash the ESP32 from bytes in memory with progress, safely.

Owns: `app/crates/firmware-flash/**` (incl. `examples/flash_cli.rs`), `app/scripts/stage-firmware.ps1`.

Steps: manifest type and parser; segment checks (section 8); `FlashRunner` impl over espflash 4.7.0
(`Connection`, `Flasher::connect`, `write_bins_to_flash`, `erase_region`); progress mapping; staging
script (reads `FW_VERSION` from `firmware/src/main.c`, sha256, factory offset from `partitions.csv`);
`flash_cli --port COMx --dir <pio build dir> [--erase-nvs]`.

Acceptance:

```powershell
cargo clippy -p firmware-flash --all-targets -- -D warnings  # exit 0
cargo test -p firmware-flash                                  # ok, 0 failed
pwsh scripts/stage-firmware.ps1 -From ..\firmware\.pio\build\esp32dev   # writes src-tauri\firmware\manifest.json
# With hardware: cargo run -p firmware-flash --release --example flash_cli -- --port COM5 --dir ..\firmware\.pio\build\esp32dev
#   ends with "done"; python ../pc/bridge.py --port COM5 shows "[esp32] procon-bridge 0.x.y boot" after EN
```

### WP9: CI, docs, release scripts

Goal: CI covers the app; docs describe it; a release can be built.

Owns: `.github/workflows/ci.yml` (new jobs, section 2.4), `.github/dependabot.yml` (append cargo and npm),
`app/README.md`, `app/scripts/portable.ps1`, `docs/RELEASE.md` (new, Better Cam structure incl. the
unsigned-installer section), edits to `README.md` (Quick start with the app; Python moves to "reference
CLI"), `CONTRIBUTING.md` (layout, dev setup, protocol rule of section 2.3), `docs/ARCHITECTURE.md`
(components and threads of the app), `pc/README.md` (reference note at the top), `THIRD_PARTY.md` (Rust
and npm dependencies), `CHANGELOG.md` (Unreleased entry; merge with the firmware agent's entries, do not
rewrite them).

Acceptance: CI green on a PR branch for all jobs (`app-rust` on both OSes, `golden-drift`,
`app-frontend`, `app-windows` with the installer and portable zip artifacts); `npm run portable` writes
`target\release\bundle\portable\Procon-Bridge-<version>-portable.zip`; links in edited docs resolve.

### WP10: Hardware validation and latency A/B (manual)

Goal: the app is proven at least as fast as Python on the dev PC with the Omega and the ESP32, and the
checklist passes.

Owns: `docs/LATENCY.md` (new "App vs Python" table and results), `docs/RELEASE.md` (test record).

Steps: section 12.2 runs (Python, app MMCSS, app TIME_CRITICAL; 60 s each, three times, idle PC and with a
CPU load such as a game benchmark); set the priority default by the result; run the section 12.3
checklist and record every item with pass/fail.

Acceptance: app PC avg ≤ Python PC avg and RTT avg ≤ Python RTT avg + 0.05 ms in the same session; p99
≤ 0.06 ms and max ≤ 0.20 ms on the idle PC; checklist items 1–18 recorded, failures filed as issues.
