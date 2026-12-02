# ESP32 Pro Controller emulator (firmware)

Part of [esp32-procon-bridge](../README.md) ([PC half](../app/README.md), [architecture](../docs/ARCHITECTURE.md),
[latency test plan](../docs/LATENCY.md)).

The ESP32 half of the controller -> PC -> ESP32 -> Switch 2 bridge. It pairs with a Nintendo Switch over
Bluetooth Classic as a **Pro Controller** and fills the Switch's input reports from frames the PC
sends over the USB-serial cable. Serial contract: [`../docs/PROTOCOL.md`](../docs/PROTOCOL.md) (fixed; this
firmware implements it as written).

```
PC  --UART0 921600 8N1, INPUT/COMMAND frames-->  ESP32  --Bluetooth Classic HID-->  Switch
PC  <--RUMBLE / STATUS / LOG frames-------------  ESP32  <--output reports 0x01/0x10--  Switch
```

The firmware is written in Rust on ESP-IDF v5.5.3 (`std`, esp-idf-sys, esp-idf-hal, esp-idf-svc) and runs the
bridge state machine of [procon-fw-core](../app/crates/procon-fw-core) on Espressif's C Bluedroid stack. It replaced
the C firmware (0.3.0 and before) in 0.4.0 with the same behaviour, cores, priorities, timings and NVS keys. The
design is [docs/V2-DESIGN.md](../docs/V2-DESIGN.md) part A.

> **Status: experimental.** The behaviour described below was measured on a real Switch 2 (Change Grip/Order
> screen): the ESP32 is found, pairs, completes the handshake, reaches STATUS 4 (streaming) with player light 1,
> reconnects to the bonded console after a reset or a drop, and holds the link at 125 reports a second with none
> refused for 5 minutes at a time. Nothing else is verified there (input accuracy and gyro in a game, long play,
> sleep and wake). That list was first measured on the C firmware; the Rust firmware is held to it by the hardware
> parity checklist (V2-DESIGN 3.12.4, results in `docs/PARITY.md`),
> [HW-PARITY-INPUTS.md](HW-PARITY-INPUTS.md) says what to watch for. Hardware test results are welcome (see
> [`../docs/LATENCY.md`](../docs/LATENCY.md) and [`../CONTRIBUTING.md`](../CONTRIBUTING.md)). Read "Known limitations"
> before trusting any behaviour on a real console.

## Hardware

Any classic ESP32-WROOM-32 dev board with a USB-UART chip on UART0 (CP2102 or CH340), such as the
Elegoo ESP32 starter kit board. S2/S3/C3/C6 do **not** work: only the original ESP32 has
Bluetooth Classic. Boards are data files in [`../boards`](../boards) ([docs/BOARDS.md](../docs/BOARDS.md)).

## Layout

```
Cargo.toml  Cargo.lock  rust-toolchain.toml  build.rs
.cargo/config.toml         target, linker, IDF version, env
.cargo/debug-log.toml      the debug-log build (own sdkconfig layer and target dir)
sdkconfig.defaults         the C firmware's settings, plus the Rust additions (see its header)
sdkconfig.debug            the debug layer
components/procon_bt_shim/ the C shim: Bluedroid's private structs and the esp_log hook (see below)
scripts/images.sh          the three flash images, their checks and build.json
HW-PARITY-INPUTS.md        what to watch for on hardware, item by item (for the parity session)
src/main.rs                boot sequence (main.c)
src/app.rs                 the one Bridge (a static), the task wake-ups, the start of the tasks
src/link.rs                the UART link: RX task, parser, TX helpers, panic frame
src/send.rs  mgr.rs  status.rs  the three tasks around Bridge::send_step, mgr_poll, status_tick
src/debug_log.rs           debug build only: log drain, trace levels, stack and allocation report
src/platform/mod.rs        `Esp`: Clock, HostLink, Store, System over the IDF
src/platform/espidf/       clock, notify, tasks, NVS, UART, panic hook, chip facts, allocation counter
src/bt/bluedroid/          start (bring-up), hidd, gap, sdp, quirks: safe; ffi: the only unsafe file
```

`unsafe` is allowed in `src/platform/espidf/*` and `src/bt/bluedroid/ffi.rs` only (`unsafe_code = "deny"` in
`Cargo.toml`; CI greps for it). Everything else is safe Rust over those two layers. The firmware rules (settings,
tunables, LOG texts, INFO, the state machine) are in the crate [procon-fw-core](../app/crates/procon-fw-core), the
frames in [procon-protocol](../app/crates/procon-protocol), the board file in
[boards/](../boards/esp32-devkit/board.toml).

## What gets installed, and what it costs

| What | Version | Where | Size (Windows, measured) |
|---|---|---|---|
| `espup` | 0.19.0 | `~/.cargo/bin` | 11 MB |
| `ldproxy` | 0.3.5 | `~/.cargo/bin` | 1.4 MB |
| `espflash` | 4.7.0 | `~/.cargo/bin` | 17 MB |
| esp Rust toolchain (Xtensa rustc, std sources, libclang) | 1.100.0.0 | `~/.rustup/toolchains/esp` | 0.8 GB |
| ESP-IDF | v5.5.3 (pinned: the release the C firmware shipped on; v5.5.6 is newer, an IDF upgrade is a separate, hardware-tested change) | `~/.espressif/esp-idf/v5.5.3` | 0.6 GB |
| IDF tools: `xtensa-esp-elf` GCC 14.2.0, cmake, ninja, ULP, ROM ELFs, Python venv | per the IDF's `tools.json` | `~/.espressif` | 1.4 GB (+ 0.4 GB of downloads kept in `~/.espressif/dist`) |
| Cargo registry and build | | `~/.cargo/registry`, the target dir | 0.7 GB per target dir |

esp-idf-sys also installs the IDF's own clang (2.7 GB) unless told not to; `.cargo/config.toml` sets
`ESP_IDF_INSTALL_CLANG = "false"`, because bindgen uses the libclang of the esp toolchain (`LIBCLANG_PATH`).

Everything is shared between builds: `ESP_IDF_TOOLS_INSTALL_DIR = "global"` puts the IDF and its tools in
`~/.espressif`, which is also what CI caches.

## Install the toolchain

Linux, macOS, WSL (needs `git`, `python3` with `venv`, and for espflash `libudev-dev` and `pkg-config` on Linux):

```bash
cargo install espup@0.19.0 ldproxy@0.3.5 espflash@4.7.0 --locked
espup install --targets esp32 --toolchain-version 1.100.0.0 --std --export-file ~/export-esp.sh
. ~/export-esp.sh        # in every shell that builds; it sets LIBCLANG_PATH
```

Windows (PowerShell; Git, Python 3 and the MSVC build tools must be installed, as for the app):

```powershell
cargo install espup@0.19.0 ldproxy@0.3.5 espflash@4.7.0 --locked
espup install --targets esp32 --toolchain-version 1.100.0.0 --std --export-file $HOME\export-esp.ps1
. $HOME\export-esp.ps1   # in every shell that builds
```

`espup` also writes `LIBCLANG_PATH` and a `PATH` entry (the esp clang) into your *user* environment on Windows.
That puts a second `clang` in front of every other program's. Prefer to remove both (Settings, Environment
Variables) and to dot-source `export-esp.ps1` per shell, as above: the build needs them only while it runs.

The first build downloads and installs the IDF and its tools by itself (esp-idf-sys, `ESP_IDF_VERSION = "v5.5.3"`).

## Build

```bash
cd firmware
. ~/export-esp.sh
cargo build --release                      # board esp32-devkit (PROCON_BOARD in .cargo/config.toml)
PROCON_BOARD=<id> cargo build --release    # another board of ../boards (its firmware.features must match the cargo features)
cargo build --release --features debug-log --config .cargo/debug-log.toml     # debug build
cargo clippy --release -- -D warnings
cargo fmt --check
```

The ELF is `target/xtensa-esp32-espidf/release/procon-firmware`.

### Windows: use a short target directory

The ESP-IDF build creates paths that pass Windows' 260-character limit when the target directory is deep
(and the repository sits in a long path). Build with a short `CARGO_TARGET_DIR` outside the repository:

```powershell
. $HOME\export-esp.ps1
$env:CARGO_TARGET_DIR = 'C:\t\fw'            # the debug build needs another one, for example C:\t\fwd
cargo build --release
```

`.cargo/config.toml` sets `CARGO_WORKSPACE_DIR`, so esp-idf-sys still finds `sdkconfig.defaults` and the shim
component with the target directory elsewhere. WSL needs none of this. The debug build uses its own target
directory (`target-debuglog`, or the second short one) so that the two IDF configurations never rebuild each other.

If you change a file of `components/procon_bt_shim` (its `CMakeLists.txt`, `Kconfig` or a C file, not the header),
run `cargo clean -p esp-idf-sys --release` first: esp-idf-sys only rebuilds the IDF when its own inputs change.

### Tunables and build tags

- `PROCON_*` environment variables override the build-time tunables of
  [procon-fw-core](../app/crates/procon-fw-core/src/tunables.rs) (the former `config.h` values of the C firmware), range
  checked: `PROCON_CFG_MIN_GAP_MS=30 cargo build --release`. An unknown `PROCON_*` name fails the build.
- `PROCON_GIT=<short sha>[-dirty]` is the build tag INFO reports.
- `PROCON_DEBUG_HOST=48:F1:EB:00:11:22` (debug build only) fixes the host address the debug build pages.
- `build.rs` writes the generated constants to `OUT_DIR` (`board.rs`, `tunables.rs`, `build_info.rs`), fails when the
  board is unknown or not buildable by this crate, and when `--features debug-log` and the `sdkconfig.debug` layer
  do not come together.

## Images

```bash
bash scripts/images.sh [--board esp32-devkit] [--target-dir DIR] [--out DIR] [--variant debug-log] [-- <cargo args>]
```

(Run it with `bash`: a checkout on Windows does not keep the executable bit. The cargo arguments after `--` are the
ones of the build, for example `-- --locked` or, for the debug-log build,
`--variant debug-log --target-dir target-debuglog -- --locked --features debug-log --config .cargo/debug-log.toml`;
the script needs them to ask cargo which IDF build the ELF came from, see the table.)

Writes `bootloader.bin`, `partitions.bin`, `firmware.bin` and `build.json` into `out/<board>` and checks them:

| Image | How | Check |
|---|---|---|
| `firmware.bin` | `espflash save-image --chip esp32 --flash-size 4mb --flash-mode dio --flash-freq 40mhz` on the ELF | header bytes 2..3 (`02 20`) equal the board file's and the C firmware's (frozen in the script); fits the app partition (0x180000), warns above the 1,100,000 byte budget |
| `partitions.bin` | `espflash partition-table ../boards/<id>/partitions.csv --to-binary` | sha256 `a11982a2601a607baadac94c0f21fdb7fdbf910249ed5ba58af40be62c2ee98a`, the table the C firmware shipped (frozen in the script) |
| `bootloader.bin` | the one esp-idf-sys built for **this** build: cargo names it (`cargo build --message-format=json`, the `out_dir` of esp-idf-sys, read by `scripts/idf_out_dir.py`), never a glob: a target directory can hold several IDF builds (an older opt-level, a restored CI cache). The script fails when cargo names none or two, and when its own `cargo build` would have rebuilt the firmware | fits before the partition table (0x7000); names ESP-IDF v5.5.3 |

The script needs a bash (Linux, WSL, Git Bash), `espflash`, `cargo` (the esp environment), and Python 3.11 or newer.
`scripts/prune_idf_builds.sh <target-dir> -- <cargo args>` deletes the IDF builds the current one does not use (CI runs it
before the cache is saved). The debug-log build is its own
artifact (`build.json` has `"debug": true`) and is never bundled in the app.

## Flash

Use the app's *Flash from file* with the folder of the three images, or its `flash_cli` example (the checked path: it
refuses an image that does not fit the board, keeps the `nvs` range and verifies). There is no cargo `runner`: `cargo
run` would let espflash write its own default bootloader and partition table. Never use `--monitor`: UART0 carries the
binary protocol, and the IDF console is off (`CONFIG_ESP_CONSOLE_NONE`); reading the port with a terminal shows binary
noise, and logs travel as `LOG` frames that the PC bridge prints.

```bash
# from app/: the example of crates/firmware-flash (--dry-run prints the plan and writes nothing)
cargo run -p firmware-flash --example flash_cli -- --port COM5 --dir ../firmware/out/esp32-devkit

# or by hand
espflash write-bin --baud 460800 0x1000 out/esp32-devkit/bootloader.bin
espflash write-bin --baud 460800 0x8000 out/esp32-devkit/partitions.bin
espflash write-bin --baud 460800 0x10000 out/esp32-devkit/firmware.bin
```

- Close the PC bridge app first: only one program may hold the serial port.
- If the upload cannot enter the bootloader, hold **BOOT**, tap **EN**, release BOOT, retry.
- A normal flash does not touch the `nvs` partition, so the stored Switch and the pairing keys survive a re-flash
  (the Rust firmware reads the same keys as the C one). Erasing `nvs` (`flash_cli --erase-nvs`, or the app's option)
  wipes them: pair again afterwards.
- The release bundle in the app (*Flash bundled firmware*) holds these three images per board.

## The C shim

`components/procon_bt_shim` is one ESP-IDF component, registered with esp-idf-sys through
`[[package.metadata.esp-idf-sys.extra_components]]` in `Cargo.toml`. It holds what cannot be written safely in Rust:
`bt_shim.c` (the former C firmware's `bt_btc.c` with a `shim_` prefix, logic unchanged: it reads Bluedroid's private
`tACL_CONN`, `tBTM_PM_MCB`, `tHID_CONN`, `btm_cb`, `l2cb`, `hd_cb`), and `debug_hook.c` (the `esp_log` `vprintf` hook,
because stable Rust cannot take a `va_list`). Its public header `include/procon_bt_shim.h` has plain C types only;
bindgen turns it into `esp_idf_sys::shim`, and `src/bt/bluedroid/ffi.rs` wraps every call. No project logic goes in
the shim.

- It is compiled with the bt component's private include directories (the list of the C firmware's CMake file)
  against exactly this IDF, with `-Wall -Werror`. esp-idf-sys passes `-w` (no warnings) for the whole IDF; the
  component's `CMakeLists.txt` removes it for its own files, so `-Werror` means something.
- `CONFIG_PROCON_DEBUG_LOG` (component `Kconfig`, set by `sdkconfig.debug`) compiles the hook in. The debug functions
  exist in every build and do nothing without it.
- Two functions are not stack operations, both in `chip_info.c`, because the esp-idf-sys bindings cannot express
  them: `shim_chip_revision` (they do not include `esp_chip_info.h`) and `shim_bt_controller_init_default`
  (`BT_CONTROLLER_INIT_CONFIG_DEFAULT()` is a function-like C macro that fills the controller config from this
  build's sdkconfig; bindgen skips it, and copying its fields into Rust would be a guess that breaks silently).

## sdkconfig

`sdkconfig.defaults` is the C firmware's file, so Bluedroid, NVS and the bootloader behave the same (the file's
header lists every difference and why): the two stack sizes (main task 8192, BTC task 6144, because Rust formatting
needs more stack than `vsnprintf`; in the debug layer BTC is 8192 against the C debug build's 6144, the same 2048 for
the trace on top of each normal stack), the missing partition-table lines (the table is produced from
`boards/<id>/partitions.csv`, the app reads it from flash), and a few Rust additions. Keep every other key as it is:
the shipped timing was tuned on it.

`CONFIG_COMPILER_OPTIMIZATION_DEBUG=y` matters too: the IDF's C code is built `-Og`, as in the C firmware.
esp-idf-sys derives that from the opt-level of its own package, so `Cargo.toml` sets
`[profile.release.package.esp-idf-sys] opt-level = 1` (with `"s"` it would be `-Os`); the Rust code stays `"s"`.

## CI

Job `firmware-rs-build` of [ci.yml](../.github/workflows/ci.yml), one run per board of `boards ... matrix`:
the `unsafe` check, build, clippy, fmt, the images and their checks (the frozen `partitions.bin` hash among them),
the debug-log build and images, the tunables checks, and last the pruning of stale IDF builds. Artifacts:
`firmware-<board>` and `firmware-<board>-debug-log` (the `stage` example reads their `build.json`). The job
`app-windows` stages the `firmware-<board>` artifacts into the bundle the app embeds and checks it.

- Cache: `~/.rustup/toolchains/esp`, the three tools, `~/.espressif/{esp-idf,tools,python_env}` (not `dist`, the
  download archives), `firmware/target` and `target-debuglog`. Key: board, the pinned versions, and the hash of
  `Cargo.lock`, `sdkconfig.*` and `components/**` (not `boards/**`: the board files do not enter the IDF build); a
  change of any of them still restores the previous cache and rebuilds only what changed. The step "Prune stale IDF
  builds" runs before the cache is saved and deletes every esp-idf-sys build directory but the current one, so a
  cache does not grow by one IDF build (about 250 MB) per key.
- Cold run (empty cache): installing the tools, the esp toolchain and the IDF with its tools, then two IDF
  compiles: plan for about 30 to 40 minutes. Warm run (hit): a few minutes.
- The size gate fails above the app partition (1,572,864 bytes) and warns above the 1,100,000 byte budget.

## Implementation

What the firmware does is the parity list of [docs/V2-DESIGN.md](../docs/V2-DESIGN.md) section 2 (F01-F82). The
decisions of F17-F81 are the bridge core's: `app/crates/procon-fw-core/src/bridge/README.md` maps each id to its
function and its simulation test. This crate does the rest, in the order of the C firmware's `main.c` and
`bt_hid_start`.

### Boot (`src/main.rs`)

1. `panic::install` (the hook: LOG `panic: <file>:<line>`, then the abort), then `nvs_store::init` (F01: erase and
   initialise again on `NO_FREE_PAGES` / `NEW_VERSION_FOUND`).
2. `Bridge::load_settings` (F02), before the link starts.
3. `link::start`: the UART driver is installed from the `link_rx` task on core 1 (F09, F10); the boot waits up to 2 s
   (F03). Debug build: `debug_log::start` (F80).
4. `Bridge::boot`: neutral RUMBLE, INFO, `procon-bridge <ver> boot, reset reason <n>`, `settings: ...` (F04, F82, F05).
   `nvs init failed 0x..` / `bluetooth start failed 0x..` follow on a failure (F06).
5. `bt::bluedroid::start::start` (F45-F49), see below; then the main task only sleeps, and after a failed start it
   pushes STATUS idle every second (F06).

### Bluetooth bring-up (`src/bt/bluedroid/start.rs`)

| Step | Call | ID |
|---|---|---|
| BD address: NVS `bdaddr` if unicast, else OUI `7C:BB:8A` + 3 random bytes, saved; base MAC = address minus 2 in the last byte | `bd_addr_policy`, `esp_base_mac_addr_set` | F45 |
| BLE memory released; controller init (the shim: the config is a C macro) and enable Classic; `esp_bt_sleep_disable`; TX power N0..P9 | `esp_bt_controller_*`, `esp_bredr_tx_power_set` | F46 |
| Bluedroid init and enable; the auth-complete hook | `esp_bluedroid_*`, `shim_install_auth_complete_hook` | F47, F54 |
| `Bridge::bt_started` (stored host, the three set-up LOG lines) | | F45-F47 |
| GAP callback, name `Pro Controller`, SSP IO capability "none"; SSP confirm and PIN `0000` replies in `gap.rs` | `esp_bt_gap_*` | F48 |
| HID device callback, `esp_bt_hid_device_init`; INIT registers the app (170-byte descriptor, 50-byte SDP strings, subclass 0x08, zero QoS) | `hidd.rs` | F31, F49 |
| REGISTER_APP: CoD 0x002508 set before scan, SDP init and the Device ID record (`sdp.rs`), the three Bluetooth tasks start, then the bridge links the policy and pairs or reconnects | `hidd.rs`, `app::start_tasks` | F49 |

### Tasks (docs/V2-DESIGN.md 3.6; D8: same cores, priorities and periods as the C firmware)

| Task | Core | Prio | Stack | Loop |
|---|---|---|---|---|
| `link_rx` | 1 | 6 | 6144 | read, parse, PONG, `Bridge::on_input` / `on_input_end` / `on_command` / `on_config` (`link.rs`) |
| `bt_send` | 1 | 8 | 6144 | `Bridge::send_step`: `Idle` = wait for a wake; `Wait` = arm the `esp_timer` one-shot, wait `max(gap, wait) + 20 ms`; `Sent` = go again (`send.rs`, F36) |
| `bt_mgr` | 1 | 4 | 8192 | wait for a wake, 200 ms at most, then `Bridge::mgr_poll` (`mgr.rs`) |
| `bt_status` | 1 | 3 | 4096 | 1 s sleep, then `Bridge::status_tick` (`status.rs`) |
| `dbg_log` (debug) | 1 | 2 | 4096 | drain the shim's log ring into LOG frames (`debug_log.rs`) |
| BTC, BTU, controller, `esp_timer` | 0 | IDF | IDF (BTC 6144) | Bluedroid; every stack callback runs in BTC |

The priorities and the core are tunables (`PROCON_SEND_TASK_PRIO`, `PROCON_RX_TASK_PRIO`, `PROCON_MGR_TASK_PRIO`,
`PROCON_STATUS_TASK_PRIO`, `PROCON_TASK_CORE`). The wake-ups are FreeRTOS task notifications
(`platform/espidf/notify.rs`): one bit mask, every wake re-evaluates, as in C.

### Hot paths

`link_rx`, `bt_send` and every Bluedroid callback allocate nothing, format nothing per report, and hold no lock
across a stack call: the buffers are static or on the stack, LOG is written on state changes only, and the bridge's
shared state is behind the global `critical-section` of `platform/espidf/critical.rs` (an IDF spinlock with interrupts masked; copies of at most 48 bytes). The debug build
checks it: a counting global allocator reports allocations on those tasks (`hot allocs:`), and the stack high-water
of every task is logged 10 s into streaming and every 60 s after (`stack hw:`).

### Where the rest of the parity list lives

| IDs | Home |
|---|---|
| F01-F06, F82 (boot) | `main.rs`, `Bridge::boot` |
| F07, F08 | `sdkconfig.defaults`, `build.rs` |
| F09-F16 (the link) | `link.rs`, `platform/espidf/uart_link.rs` |
| F17-F30, F32-F44, F51-F53, F56-F81 | `procon-fw-core` `bridge` (`bridge/README.md`) |
| F31 | `bt/bluedroid/hidd.rs` over `core::identity` |
| F45-F49 | `bt/bluedroid/start.rs`, `hidd.rs`, `gap.rs`, `sdp.rs` |
| F36 | `send.rs` |
| F50, F79 (NVS) | `platform/espidf/nvs_store.rs`, `Bridge::mgr_poll` |
| F54, F55, F57, F58, F60-F62, F66 (stack repairs) | the shim, through `bt/bluedroid/quirks.rs` |
| F80, F81 | `debug_log.rs`, `components/procon_bt_shim/debug_hook.c`, the core's `debug-cmds` |

Every id with its `file:line`: [F-COVERAGE.md](F-COVERAGE.md). What to look at on a chip, item by item:
[HW-PARITY-INPUTS.md](HW-PARITY-INPUTS.md).

## Pairing with the Switch 2

First time (nothing stored in the ESP32), or after a reset of the pairing:

1. Power the ESP32 and start the PC bridge. Its `STATUS` shows state 1 (discoverable) and the log
   says `pairing: discoverable as 'Pro Controller'`, then `class of device 0x002508`.
2. On the Switch 2: **HOME -> Controllers -> Change Grip/Order**. Leave that screen open.
3. The ESP32 appears as a Pro Controller and pairs by itself (Just Works, no PIN).
4. When the Switch asks, press **L + R** on the controller (hold L and R on the Scuf). Emulated
   controllers must do this after a reconnection in this menu (nxbt notes).
5. Leave the menu. `STATUS` goes 3 (handshake) then 4 (streaming) and the player light on the
   Switch screen shows player 1.

Next times: switch the Switch 2 on, start the PC app with a controller connected. The ESP32 knows the
console's address (NVS key `host`) and, once the app sends INPUT, connects to it directly, the same
thing a real Pro Controller does when you press a button. The console must be awake. If it is not
found, the ESP32 retries every 1.5 to 5 s and stays connectable, so waking the console and pressing
a button on the Scuf is enough. With the app closed the ESP32 stays in standby (next section), however
long it is powered.

### Standby: the Switch sees the controller only while the app streams

A powered ESP32 must not show up on the Switch as a phantom controller while nobody plays. The firmware
therefore treats INPUT frames as proof that the PC app is there (PROTOCOL.md, "Firmware behaviour: host
presence and standby"):

- **Host present** = an INPUT frame arrived within `PROCON_HOST_IDLE_MS` (default 2000 ms; `0` switches the
  rule off, as in 0.4.0; any other value must be 500 or more, the build refuses a smaller one). The app sends
  INPUT only while a controller is connected and the bridge runs.
- **Standby** = host absent: no paging, not connectable, not discoverable, STATUS 0. At boot with a stored
  Switch: LOG `standby: waiting for input from the PC`.
- First INPUT: LOG `input from the PC: connecting to the Switch`, then the normal reconnect (STATUS 2, 3, 4).
- No INPUT for 2 s while connected or paging: LOG `standby: no input from the PC for 2 s, Switch link
  released` (connected) or `..., not paging the Switch`. The link is ended with an HCI Disconnect (no
  virtual-cable unplug, the bond stays), so the Switch drops the controller and nothing pages it again until
  INPUT returns. The stuck-link watchdog ignores a link that is being released, so it never counts a strike or
  restarts the firmware for it. A link that does not drop is released again every second; from the third
  try the HID layer is asked to close it too (LOG `standby: Switch link still up, closing the HID link as
  well`), and after 10 s the firmware restarts (LOG `standby: Switch link still up after 10 s, restarting the
  firmware`; after 2 s when the stack has no ACL record for the link, `standby: ACL disconnect not sent`).
  The bond is in NVS, so the next boot takes it from there.
- A link that opens in standby anyway (a page the Switch answers after the app left, or the Switch paging
  first) is released at once, before the handshake is announced: LOG `standby: Switch link opened while the
  PC is absent, releasing it`, no STATUS 3, no 0x30.
- Every standby entry logs the controller's own scan enable (`hci 0x0C19 status 0x00: 00`, nothing scans) 0.5 s
  later: that line is the proof of "not connectable".
- Pairing mode (COMMAND 0x01) and a pairing link up to its first STATUS 4 ignore the rule. So does the
  Switch's own "remove controller" (virtual-cable unplug): it forgets the bond, even in standby, and the ESP32
  is discoverable (STATUS 1) until it is paired again, with or without the app (LOG `Switch unplugged us;
  waiting for pairing`).
- A Switch that went to sleep (subcommand 0x06) still waits for a button press, not for INPUT frames. A
  wake-up attempt (button press, 30 s of paging) that the app leaves ends in StandbyAsleep, not in Standby:
  the button press that started it was the last one.

```mermaid
stateDiagram-v2
    [*] --> Standby: boot, Switch stored, no INPUT
    [*] --> Pairing: boot, no Switch stored
    Standby --> Connecting: INPUT (page the Switch)
    Connecting --> Connected: Switch answers
    Connected --> Streaming: handshake done
    Connecting --> Standby: no INPUT for 2 s
    Connected --> Standby: no INPUT for 2 s (ACL disconnect)
    Streaming --> Standby: no INPUT for 2 s (ACL disconnect)
    Streaming --> Asleep: Switch sleeps (sub 0x06)
    Asleep --> WakeAttempt: INPUT with a button
    WakeAttempt --> Connected: Switch answers
    WakeAttempt --> Asleep: no answer for 30 s
    WakeAttempt --> StandbyAsleep: no INPUT for 2 s (asleep kept)
    Asleep --> StandbyAsleep: no INPUT for 2 s
    StandbyAsleep --> Asleep: INPUT (still needs a button)
    Standby --> Pairing: COMMAND 0x01, or the Switch removes the controller
    Asleep --> Pairing: COMMAND 0x01
    Pairing --> Connected: Switch pairs (STATUS 3, 4 with no INPUT too)
```

STATUS is 0 in Standby, Asleep and StandbyAsleep, 1 in Pairing, 2 in Connecting and WakeAttempt, 3 and 4 when
connected.

### Switch goes to sleep

When the Switch sends subcommand 0x06 (set HCI state) with argument 0 (disconnect), which it does
when it goes to sleep or powers a controller off, the ESP32 disconnects and then **stays idle**:
`STATUS` state 0, not discoverable, no reconnect attempts (the 1 s auto-reconnect of an unplanned
drop is skipped). It stays connectable, so the console can still page it. Like a real Pro
Controller it resumes reconnecting (state 2) when the PC sends an INPUT frame with any button
pressed (the unused and charging-grip bits do not count). If that reconnect has not produced a
link after 30 s, it goes idle again (state 0, connectable, not discoverable) until the next button
press. Any other disconnect (out of range,
Switch rebooted) still reconnects by itself after 1 s. COMMAND 0x01 (forget) works from idle and
still forces pairing mode (state 1).

Do not pair the Switch 2 with the ESP32 while a Switch 1 or another console is connected to it:
the ESP32 holds one host at a time.

### If the Switch 2 never offers or pages the ESP32

- Power-cycle the console (hold Power, Turn Off; sleep is not enough). A Switch 2 can get into a
  state where it refuses Secure Simple Pairing with every device, commercial controllers
  included (it detaches with Authentication Failure about 50 ms in). Reproduce with a real
  controller before blaming this firmware.
- The `LOG` line `class of device 0x...` must read `0x002508`. The Switch 2 only pages a
  controller whose Class of Device is exactly that (it includes the "limited discoverable" bit
  0x2000). See the caveats below.
- Check from the PC that the ESP32 answers a Bluetooth inquiry at all, with the tool in
  [Is it visible?](#is-it-visible-pc-side-inquiry-check) below, before blaming the console.
- The Switch leaves Change Grip/Order after the first A press (or L+R) that registers a fresh
  pairing, and a console that is no longer on that screen does not page a forgotten controller:
  after `COMMAND 0x01` (forget) or `--pair` it cannot be paired again until the screen is open. If the
  Switch is still bonded, the debug build can get the session back (see "Debug build").

### Pairs, then drops at once (`auth ok`, `acl disconnected, reason 0x113`, `connect failed`)

Fixed in this version; symptom and cause, in case it comes back after an ESP-IDF update. The Switch
2 paged the ESP32, authenticated (SSP, Just Works), stayed connected about 5 s and then terminated the
link (HCI reason 0x13 = remote user terminated; Bluedroid reports `0x100 | reason`) without the HID
channels ever opening. Trace (debug build below) of one attempt, times in ms:

```
31650 L2CAP connect request, PSM 0x11 (HID control)  -> CID 0x41, security check starts
31655 BTM: "Start authentication"   (HCI Authentication_Requested, a second authentication)
31660 L2CAP connect request, PSM 0x13 (HID interrupt) -> CID 0x40, no security needed
31663 BT_HIDD hidd_l2cif_connect_ind: "incoming INTR without CTRL, rejecting"   (result 4, no resources)
31685 control channel accepted at last (after the extra authentication), configured at 31711
31711 .. 36199 the Switch sends nothing, never retries PSM 0x13, then disconnects (reason 0x13)
```

Cause: the Switch opens PSM 0x11 and PSM 0x13 back to back, without waiting for the control channel.
For a peer that does not support Secure Connections (the Switch), ESP-IDF's Bluedroid clears the link's
authenticated flag before it accepts any incoming L2CAP channel and authenticates again, unless the ACL
record carries `BTM_ACL_LEGACY_AUTH_SELF` ("we authenticated the peer ourselves"; `btm_sec.c`,
`btm_sec_execute_procedure`, the Bluetooth Impersonation Attack countermeasure). The Switch
authenticates us and never asks us to authenticate it, so the flag is never set. The extra
authentication takes about 30 ms, the interrupt channel request arrives in that time, and the HID
device (`hidd_conn.c`) accepts PSM 0x13 only after PSM 0x11 was accepted, so it rejects it.

Fix (`components/procon_bt_shim/bt_shim.c`): set `BTM_ACL_LEGACY_AUTH_SELF` ourselves, so the control channel is accepted at once
and the interrupt channel finds it open: for a fresh pairing in a wrapper around BTM's
authentication-complete callback (same Bluedroid task, right after the stack reset the flag; SSP
authenticates both sides, so the flag is true), for a reconnection of the stored host when the ACL link
comes up (GAP `ESP_BT_GAP_ACL_CONN_CMPL_STAT_EVT`). A stranger keeps the stack's full check. Lowering the
security level of PSM 0x11 does not help: for SSP peers the stack forces authenticate + encrypt on
every PSM except SDP.

### Connected but nothing works: `rep 0`, about 15 refused a second, no subcommands (stuck link)

Fixed in this version for the reconnection case, and caught by a watchdog for every other case.
Symptom (seen on a Switch 2 after it dropped the link, HCI reason 0x13, and the ESP32 reconnected):
`STATUS 3` (handshake) for ever, STATS `rep 0 ref 15..21`, effective gap 100 ms, enqueue time under
1 ms (the refusal is immediate), no `sub 0x..` LOG lines at all: the Switch never starts its handshake
because it never receives a report.

**Cause 1, found and fixed: a stale flag in Bluedroid's HID layer.** The refusal is `HID_ERR_CONGESTED`
(status 1, reason 8 in the `send refused (status 1 reason 8)` LOG line) from `hidd_conn_send_data`
(`hidd_conn.c`), returned at once, before anything reaches L2CAP, while the layer's
`HID_CONN_FLAGS_CONGESTED` bit is set. The bit is set by L2CAP's congestion callback and cleared by the
opposite callback, which the layer ignores once the connection is "unused". Its `conn_flags` are reset
to 0 only for an *incoming* control connection (`hidd_l2cif_connect_ind`); our reconnection is an
*outgoing* one (`hidd_conn_initiate` only ORs in `IS_ORIG`). A link that dies while the channel is
congested therefore leaves the bit set for the next connection, every send is refused, no data reaches
L2CAP, no callback can clear it: stuck until a restart. The Switch 2 link is congested for part of every
second in sniff mode, so this is likely.

Proof, debug build (`COMMAND 0x76` switches the fixes off, `0x77` terminates the ACL link abruptly like
the Switch does, `0x75` sets the bit by hand): with the fixes off and sniff allowed, 14 abrupt
disconnects gave 5 reconnections that stuck exactly as above; the watchdog's diagnostic showed
`hid layer: flags 0x3F` (originator, all four configuration-done bits and the congested bit, all
stale) and its repair cleared the bit and restored streaming in 1.5 s. With the fixes on, the same 14
disconnects gave 0 stuck reconnections. `COMMAND 0x75` alone on a live link gives the same signature
(`rep 0 ref 21`, enqueue 0.9 ms, gap 100). A natural occurrence (the Switch terminated the link 0.7 s
after an A press on its pairing screen, then three reconnections in a row never started the handshake,
and only a restart cured them) was seen before the diagnostics existed.

**Cause 2, mitigated, not understood: the link stalls while the Switch leaves sniff.** Seen once more
naturally (sniff allowed by a stored setting, an A press on the pairing screen 40 s after a fresh
pairing): refusals escalated (gap 12, 24, 48, 96, 100 ms) within 0.7 s, `link mode: ... now active`
(the Switch left sniff), the Switch's subcommand 0x48 still arrived (so receiving works), the HID
congested bit was set but L2CAP itself stayed congested after the watchdog cleared it (`rep 0 ref 21`
for 5 s), and an HCI disconnect did not complete (the Switch no longer acked): only the firmware
restart restored the link (the stored host reconnected 2.4 s later). The first failing run of the task
has the same shape (escalation, `now active`, refusals for 17 s, then the Switch's 0x13 drop). With
`sniff=0` the link is active before this can happen; whether that avoids it was not tested (the Switch
had left its pairing screen and no longer pages a forgotten controller), the watchdog is the safety net.

**The watchdog** (`procon-fw-core` `watch.rs`, polled by the manager task every 200 ms) acts when fewer than 10
reports (`LINK_WATCH_MIN_REPORTS`) were accepted in 1.5 s (`PROCON_WATCH_REPAIR_MS`) while the link is up
and not closing:

| After | Does | LOG |
|---|---|---|
| 1.5 s | clears the HID congested bit, repairs a pending power-manager state (drops the stale marker, Exit_Sniff_Mode, pokes L2CAP) | `watchdog: link stuck, repair: ...`, `watchdog: hid layer: flags .. conn state .. cids ..`, `watchdog: l2cap: controller window .. of .. buffers, link ..` |
| 2.5 s (`PROCON_WATCH_DISCONNECT_MS`) | HCI Disconnect of the ACL link; the normal reconnect follows | `watchdog: no report accepted for 2500 ms, dropping the link (n)` |
| the second such drop with no streaming link between, or 4.5 s (`PROCON_WATCH_RESTART_MS`) | `esp_restart()` after a neutral RUMBLE; the stored host reconnects by itself | `watchdog: link stuck again, restarting the firmware` |

Measured recovery: 1.5 s for a stale HID bit, about 6 s (4.5 s plus the 3 s restart and reconnect) when
the radio link itself is stuck. The Switch gives up on a silent controller after about 17 s.

Also fixed: the HID flags are reset when a link closes and before every connect request (queued ahead
of it in the BTC task), and a stale congested bit is cleared when the link opens (`hid: stale congested
flag cleared at connect`).

### Is it visible? (PC-side inquiry check)

`../tools/bt_inquiry.py` runs a real Bluetooth Classic inquiry from Windows (Win32
`BluetoothFindFirstDevice` with `fIssueInquiry`, no extra packages) and prints each device with its
address, Class of Device and flags. The Windows "Add device" dialog and the WinRT `DeviceWatcher`
are not a reliable test (the latter mostly lists paired devices).

```
python tools/bt_inquiry.py --find "Pro Controller"
python tools/bt_inquiry.py --find 7C:BB:8A --repeat 3 --interval 15
```

With the ESP32 in pairing mode (state 1) the output has the line

```
7C:BB:8A:13:D7:21  CoD 0x002508 [major=peripheral minor=0x02, service bit 0x2000 (limited discoverable) set]  'Pro Controller'  flags: unknown (heard in inquiry)
```

The address is the one in the `LOG` line `bd addr`. `flags: unknown` means Windows did not know the
device before: it was heard in this inquiry. A device listed as `remembered` or `authenticated` may
come from Windows' own list, which proves nothing about discoverability. The exit code with `--find`
is 0 when found. A Windows inquiry uses the general inquiry access code only (see below).

## Debug build (Bluedroid trace over the LOG frames)

The debug build is the normal firmware plus the Bluedroid trace of HCI, BTM, L2CAP, SDP, GAP, HID device, BTA,
BTIF and BTC at DEBUG level, written by the stack through `esp_log` and sent to the PC as `LOG` frames
(`src/debug_log.rs` and the shim's `debug_hook.c`: an `esp_log_set_vprintf` hook formats into a 200-character
buffer, copies into a 12 KB ring buffer without waiting, and the low-priority `dbg_log` task sends the lines; lines
that do not fit are dropped and counted: `dbg: N log lines dropped`). Settings: [`sdkconfig.debug`](sdkconfig.debug)
on top of `sdkconfig.defaults`, in its own target directory (`target-debuglog`), so the normal build stays quiet and
the two IDF configurations never rebuild each other. The cargo feature `debug-log` also turns on the debug
commands below and the counting allocator (`hot allocs:`) and stack high-water (`stack hw:`) reports.

```
cd firmware
cargo build --release --features debug-log --config .cargo/debug-log.toml
bash scripts/images.sh --variant debug-log --target-dir target-debuglog --out out/esp32-devkit-debug-log \
  -- --locked --features debug-log --config .cargo/debug-log.toml
cd ../app; cargo run -p firmware-flash --example flash_cli -- --port COM3 --dir ../firmware/out/esp32-devkit-debug-log
cargo run -p bridge-core --release --example headless -- --port COM3 --pair 2>&1 | Out-File -Encoding utf8 run.log     # PowerShell
```

(The debug-log images are never bundled in the app: flash them from the folder, with *Flash from file* or the
`flash_cli` example above.)

The bridge prints every line as `[esp32] D (ms) BT_L2CAP: ...`; the firmware's own lines carry the same stamp
(`I (ms) app: ...`), so both interleave in order. What to read: `BT_L2CAP` connect requests and `L2CA_ConnectRsp`
results, `BT_HIDD hidd_l2cif_*` (accepted or rejected channels), `BT_BTM` security (`btm_sec_execute_procedure`,
`Start authentication`, `btm_proc_sp_req_evt`, link key type), `BT_HCI` events and commands. The trace is switched
on at boot and whenever a link drops or the watchdog fires, and **off 2.4 s into streaming** (`debug_log.rs`):
streaming at full rate used to flood the ring buffer and congest the link. Expect noise lines
(`BTM_ReadDiscoverability` every 200 ms: the firmware's own CoD check). The log level is INFO globally with the
`BT_*` tags raised to DEBUG at run time: a DEBUG default level made the firmware stay silent at boot (not
investigated).

Extra COMMAND bytes exist in this build only (send them with `procon_input --command HEX@SECONDS`, see below):

| COMMAND | Does |
|---|---|
| 0x70 | graceful HID disconnect now (the ESP32 pages the Switch again after 1 s, while the PC streams INPUT) |
| 0x72 | the same, and no paging for 20 s (tests whether the Switch pages by itself: it did not) |
| 0x77 | abrupt HCI disconnect of the ACL link, like the Switch's own drops |
| 0x71 | flips the link between "sniff allowed" and "sniff cleared" every 250 ms for 20 s (power-manager stress) |
| 0x73 / 0x74 | fake the power manager stuck in "pending" once / again after every repair for 40 s |
| 0x75 | set the HID layer's stale congested flag on the live link |
| 0x76 | toggle the stale-flag fixes off and on, to reproduce the bug they cure |

`PROCON_DEBUG_HOST=48:F1:...` (a build environment variable, debug build only) makes the debug
build page that console when none is stored, and keep it in NVS: it gets a bonded session back after a
forget when the Switch is no longer on the pairing screen (the Switch accepted a fresh pairing from a
page of ours this way).

### Testing without a gamepad: `procon_input`

```
cd app
cargo run -p bridge-core --example procon_input -- --port COM3 --pair --press L+R --at 3 --hold 0.3 --duration 120
cargo run -p bridge-core --example procon_input -- --set sniff=0 --press A --at 10 --hold 0.15 --count 20 --period 5
```

Opens the port itself (DTR/RTS low, no reset), speaks `docs/PROTOCOL.md` through the `procon-protocol` crate and
sends neutral INPUT frames (centred sticks, IMU at rest) at 250 Hz with the buttons you script, prints
LOG lines, STATUS changes and a STATS line per second. Close the app first. `--reset` pulses EN.
`--set` values are stored in NVS and stay after the run (`--set reset=0` returns to the defaults).

## Resetting the pairing

Any of these:

- **COMMAND 0x01** from the PC bridge ("forget"). The firmware sends a virtual-cable unplug to the
  Switch, deletes the stored host and every pairing key, and goes discoverable (state 1). If the
  Bluetooth stack does not answer within 3 s it restarts, which always clears it.
- The Switch removes the controller (Controllers -> Disconnect / forget): the ESP32 sees the
  virtual-cable unplug and goes discoverable by itself.

Every one of these (and every Bluetooth drop, and the restart after a stuck HID layer) also sends
a neutral `RUMBLE` frame (`00 01 40 40 00 01 40 40`) so the PC stops the motors. The firmware
sends it once at boot too, and forgets its "last rumble" cache each time, so the next real rumble
from the Switch is always sent.
- Three failed authentications in a row against the stored Switch (it forgot us) also forgets it.
- Hard reset: flash with *Erase pairing and settings* in the app's Firmware section (`flash_cli --erase-nvs`).

On the Switch side remove the old "Pro Controller" entry too (Controllers -> Change Grip/Order, or
Settings -> Controllers and Accessories) before pairing again, otherwise it may keep trying an old key.

## Behaviour summary

| Area | What it does |
|---|---|
| Identity | name `Pro Controller`, CoD `0x002508`, SDP service name "Wireless Gamepad" / provider "Nintendo", HID subclass 0x08, the 170-byte Pro Controller report descriptor, Device ID record 057E:2009, BD address `7C:BB:8A:xx:xx:xx` (random tail generated once, kept in NVS key `bdaddr`) |
| Handshake | answers output report 0x01 subcommands 0x01 0x02 0x03 0x04 0x06 0x07 0x08 0x10 0x11 0x12 0x20 0x21 0x22 0x24 0x25 0x28 0x29 0x2B 0x30 0x31 0x38 0x40 0x41 0x42 0x43 0x48 0x50 0x51 0x52; anything else gets ACK `0x80` + id + `0x03` |
| SPI flash | virtual image: serial `XAW1xxxxxxxx`, device type 3, body `#323232`, buttons and grips `#FFFFFF`, factory stick calibration centred at 2048 (+-0x700), factory IMU calibration (accel/gyro origins 0, accel coefficient 0x4000, gyro coefficient 0x343B, horizontal offsets `50 FD 00 00 C6 0F`), no user calibration (0xFF at 0x8010/0x801B/0x8026) |
| Streaming | report 0x30 (timer, battery `0x90`, buttons, sticks, vibrator byte, 3 IMU samples) every 66 ms while the handshake runs, then paced by the run-time settings: send mode 1 (default) sends when an INPUT frame arrives, at most once per min gap (default 6 ms), with arrival alignment; mode 0 sends on a fixed tick of the min gap. "Send" always means the stack accepted the report into its queue (`esp_bt_hid_device_send_report` returned, `ESP_HIDD_SEND_REPORT_EVT` came back), not air time. No 0x30 goes out once a sleep, disconnect, forget or close is under way. See "Low-latency design" |
| IMU in the report | the 3 samples are written newest first (`PROCON_IMU_NEWEST_FIRST`, default 1; INPUT frames are oldest first, SDL treats the last sample of a report as the oldest). The gyro of every sample is multiplied by `elapsed / 15` (rounded, saturated to int16, accel untouched), because the Switch assumes 15 ms of motion per report whatever the real time between reports was; `elapsed` is the real time since the last report that went out, in microseconds, capped at 100 ms. CONFIG key 0x03 picks when: 0 never, 1 only above 15 ms, 2 (default) always, so at a 6 to 8 ms gap the gyro is scaled down by about 8/15. Done while building the report; the stored INPUT frame stays as received |
| Input | INPUT frame bytes are copied unchanged (see above for the IMU); no valid INPUT for 100 ms gives neutral: no buttons, sticks centred, gyro 0 and accel (-688, 0, 4038) in all 3 samples (PROTOCOL.md) |
| Rumble | the 8 rumble bytes of output reports 0x01 and 0x10, sent as `RUMBLE` only when they change (and once after each new connection); the neutral pattern `00 01 40 40 00 01 40 40` is sent at boot and whenever the link drops, a restart or a forget happens |
| Switch sleep | subcommand 0x06 arg 0 -> disconnect, then idle (state 0) until an INPUT frame with a button pressed arrives; see "Switch goes to sleep" |
| Host presence | the Switch is paged, and may connect, only while INPUT arrived within `PROCON_HOST_IDLE_MS` (2 s); otherwise standby (state 0, hidden) and a live link is released with an ACL disconnect, bond kept (a link that will not drop is closed through the HID layer and, after 10 s, the firmware restarts); build value 0 or at least 500; see "Standby" |
| UART RX | RX FIFO full threshold 16 bytes and RX timeout 2 symbols (about 22 us) so a frame reaches the RX task right after its last byte; the task blocks for one byte (10 ms timeout), then reads whatever is already buffered without waiting; the driver is installed from the RX task, so its interrupt runs on core 1 |
| PING / CONFIG | PING is answered with PONG from the RX task the moment the frame is parsed (the clock is read with the TX lock held), before the send task is woken for any INPUT frame of the same serial read; CONFIG is validated, applied, saved to NVS by the manager task, and answered with a LOG line |
| STATUS | on every state change, on COMMAND 0x02, once a second; byte 1 is the last player-light byte the Switch set |
| INFO | protocol revision 2 (PROTOCOL.md 0x25): once at boot, right after the neutral RUMBLE and before the boot LOG lines, and on every COMMAND 0x03. Reports implementation 2 (Rust), the firmware version of `Cargo.toml`, capabilities (Classic HID, plus debug commands in the debug build), chip, chip revision, Bluetooth address, board id `esp32-devkit` and an optional build tag. The address is the stack's own once Bluetooth runs, else the one stored in NVS, or zeros in the boot INFO of a very first boot (ask again with COMMAND 0x03). A firmware older than 0.3.0 answers COMMAND 0x03 with `command: unknown 0x03` |
| STATS | once a second while STATUS is 3 or 4: see "Reading STATS" |
| LOG | boot (version, reset reason, settings), Bluetooth setup (sleep disable and TX power results), BD address, class of device, link policy, first 40 subcommands per connection (SPI reads with address), connect/disconnect, ACL disconnect reason code, auth results, link power mode (one line per second, only when the number of sniff entries changed), sniff policy changes of the live link, sniff pause length, input active/neutral, gap back-off steps (`send refused (status S reason R), gap now N ms`, `no refusal for N ms, gap back to N ms`), watchdog lines, `cfg ...` answers |
| UART | 921600 8N1 on GPIO1/GPIO3. Resyncing parser on `A5 5A` with CRC-8, replays the buffer after a bad candidate so a frame hidden behind a false sync is still found, drops stalled partial frames after 50 ms, survives the boot ROM text |
| Sniff | sniff is always allowed while the link comes up (a Switch 2 drops a link whose sniff request is refused); with CONFIG key 0x04 = 0 the link is made active once streaming starts and sniff is cleared in Bluedroid's per-peer link policy (`bta_sys_clear_policy`, from the BTC task), with a retry and a raw HCI Exit_Sniff_Mode when BTM does not wake the link; key 0x04 = 2 (**auto, the default since 0.5.1**) does that only while the Switch asks for a short sniff and accepts a long one (16 slots or more); see "Sniff mode" and "Power saving auto" |
| Stuck-link watchdog | the link is up and fewer than 10 reports were accepted in 1.5 s: repair the HID congested flag and the power-manager state; after 2.5 s drop the ACL link (the normal reconnect follows); after the second such drop without a streaming link in between (or after 4.5 s on one link), restart the firmware. See "Connected but nothing works". It sleeps while a link is closing, so a standby release never counts as a strike |

State numbers in `STATUS`: 0 idle (starting, failed, standby with no INPUT from the PC, or asleep after the Switch asked to disconnect), 1 discoverable, 2 connecting to the stored
Switch, 3 connected and handshaking, 4 streaming 0x30.

## Low-latency design

Goal: the shortest delay from an INPUT frame arriving on the serial cable to the 0x30 report
going to the Switch, without reflashing to try other settings.

Path of one frame: UART RX FIFO -> RX task (core 1, priority 6) -> `Bridge::on_input` stores and
time-stamps it; once the read is parsed (any PING of that read is answered first) `Bridge::on_input_end`
notifies the send task with `xTaskNotify` -> send task (core 1, priority 8, so it preempts the RX
task at once) -> `esp_bt_hid_device_send_report` -> Bluedroid BTC task (core 0) -> controller.

"Send" in this firmware and in STATS means the stack accepted the report into its queue: the send
call returned and `ESP_HIDD_SEND_REPORT_EVT` came back with success. The "enqueue" times (STATS
offsets 10 and 12) are the stack's enqueue time into L2CAP, not air transmission: nothing in the
HID API reports when a report left the radio.

| Part | What it does |
|---|---|
| UART | FIFO full threshold 16 bytes, RX timeout 2 symbols: a 50-byte frame reaches the task about 22 us after its last byte, not after the driver defaults (120 bytes / 10 symbols). Values in `procon-fw-core` `tunables.rs` |
| Send mode 1 (default) | sends when an INPUT frame arrives. At most one report per min gap (default 6 ms): a frame that arrives inside the gap is sent when the gap ends, one that arrives after it is sent at once. With no new frame, a keep-alive of the old state goes out `max(gap, 15 ms)` after the last report (`PROCON_KEEPALIVE_MS`; a keep-alive due exactly at the gap's end would make this mode identical to mode 0) |
| Send mode 0 | fixed tick of the min gap, from `esp_timer` microseconds |
| Waiting | an `esp_timer` one-shot (microseconds) wakes the send task at the end of the gap or hold; a new INPUT frame or config change wakes it earlier. The wait is also bounded (`max(gap, wait) + 20 ms`), so a lost wake-up costs one pass. No polling, no FreeRTOS tick quantisation |
| Arrival alignment | see "Arrival alignment" below (`PROCON_ALIGN_TO_ARRIVAL`, default 1) |
| Back-off | congestion back-off by time, see "Congestion back-off" below. The handshake still runs at 66 ms. A CONFIG for key 0x01 ends a back-off |
| Failed send call | when `esp_bt_hid_device_send_report` itself returns an error (not a refusal event), the send task holds reports for 45 ms like after a refusal instead of retrying at once |
| Closing | a Switch sleep request (subcommand 0x06), a disconnect request, a forget, a virtual-cable unplug and `ESP_HIDD_CLOSE_EVT` set a "closing" flag (cleared by the next connection): no 0x30 is sent from then on, in particular before `esp_bt_hid_device_disconnect` is called, so a send cannot make the stack page the host by itself. A send call already inside the stack at that instant is the only one that can still slip through |
| Sniff pause | the first sniff entry of a connection, if it happens before streaming starts, holds reports for `PROCON_SNIFF_PAUSE_MS` (250 ms, `tunables.rs`); a LOG line says how long they were really held. Later sniff entries (Bluedroid asks after every report) hold nothing and are only counted |
| Gyro | scaled by the real elapsed time (microseconds) since the last accepted report, see "IMU in the report" |
| Tasks | all firmware tasks on core 1. Core 0 holds the Bluetooth controller and the Bluedroid host tasks (BTC 18, BTU 19; `CONFIG_BTDM_CTRL_PINNED_TO_CORE=0`, `CONFIG_BT_BLUEDROID_PINNED_TO_CORE=0`) and the `esp_timer` task, so radio work never delays the UART or the send path |
| Bluetooth | max BR/EDR TX power (`esp_bredr_tx_power_set(N0, P9)`, +9 dBm), modem sleep off (`esp_bt_sleep_disable()`, `CONFIG_BTDM_CTRL_MODEM_SLEEP=n`, no `CONFIG_PM_ENABLE`) |
| Packet types | nothing to set: right after each ACL link comes up, Bluedroid (`btm_set_packet_types`) allows every type the controller supports, 3- and 5-slot and 2/3 Mbit EDR included, so a 0x30 report (48 + header = about 50 bytes) is not held to DH1 |
| Sniff | with CONFIG key 0x04 = 0 the live link is made active once streaming starts and sniff is cleared in Bluedroid's per-peer link policy of that link; with 2 (auto, the default since 0.5.1) only while the Switch asks for a short sniff; see "Sniff mode" and "Power saving auto" |

### Congestion back-off

The stack refuses every `esp_bt_hid_device_send_report` while the L2CAP channel is congested
(`HID_CONN_FLAGS_CONGESTED`), so a spell of congestion gives a burst of refusals, one per attempt.
The back-off reacts to the spell, not to each refusal (pure logic in `procon-fw-core` `pace.rs`, `Backoff`):

- Every refused 0x30 holds reports for `PROCON_SEND_BACKOFF_MS` (45 ms), and the unsent report's
  motion goes into the next one (the "last sent" time is rolled back only if it still is the
  refused call's time).
- The gap **doubles at most once per window**: a refusal of a send made before the last doubling, or
  reported within `PROCON_GAP_BACKOFF_WINDOW_MS` (200 ms) of it, does not double it again (up to
  `PROCON_GAP_MAX_MS`, 100 ms, if the congestion really lasts). A 150 ms spell costs one doubling
  (8 -> 16 ms).
- The gap **recovers by time**: after `PROCON_GAP_RECOVER_MS` (400 ms) without any refusal it halves
  toward the configured gap, and again after each further 400 ms. So 8 -> 16 -> 8 takes about 0.4 s
  after the spell, not the 11 to 19 s of "halve once per 100 good sends".
- The effective gap is STATS offset 24; it equals the min gap (offset 16) when there is no back-off.

### Arrival alignment

With a gap longer than the INPUT period P (6 to 8 ms against 4 ms), the age of the INPUT frame a report
carries is set by the phase of the first send and stays there. Because the send after an aligned one
is gap-driven and every cycle adds the timer / wake / build latency (50..150 us) to the phase, an
aligned send drifts away by that much per report. The send task keeps an EWMA (1/8) of P in
`Bridge::on_input`; when the gap and any hold have ended, a frame is pending and its age is at least
`PROCON_ALIGN_MIN_AGE_US` (600 us), it waits for the next INPUT, until
`min(P - age + 300 us, PROCON_ALIGN_MAX_DEFER_US)` (3500 us) at most. The next INPUT wakes the task
and goes out with an age near 0; with no INPUT, the deadline sends the pending frame. The cadence is
never faster than the gap. `pace::tests` simulates it with 50..150 us of latency and 4 ms +-200 us
pad frames: the average carried age is about 0.35 ms (2.0 ms without alignment), the shortest
interval between sends exactly the gap, 229 reports per second instead of 246 (about 7% fewer: the
price of the correcting waits). With +-400 us of jitter the average rises to about 0.75 ms.
`PROCON_ALIGN_TO_ARRIVAL=0` turns it off. On the Switch 2 with a 6 ms gap the alignment sends every
second frame: 125 reports a second, the report 0.06 to 0.2 ms behind its frame.

The first proposal for this feature was a trigger at P/2 and a 2 ms deferral. The simulation shows
the age then saws between 0 and 2 ms (average about 1 ms) because of the drift, so the defaults are
the ones above; `PROCON_ALIGN_MIN_AGE_US=0 PROCON_ALIGN_MAX_DEFER_US=2000` (build environment) restores that rule.

### Timing: INPUT arrival to send call

INPUT frames arrive every 4 ms (250 Hz, jitter 0.22 ms). A state change is carried by the first
frame after it and reaches the Switch with the next report, so its wait is the time from that
frame to the next send call.

| | mode 0, 15 ms tick (before) | mode 1, gap 6 to 8 ms (now) |
|---|---|---|
| Reports per second | 66.7 | 125 (one per second frame) |
| Wait of a state change, average | 7.5 ms (uniform over the 15 ms tick) | 4 ms (uniform over the 8 ms between reports) |
| Wait of a state change, worst | 15 ms | 8 ms |
| Age of the newest frame at the send call (the STATS wait) | 0..4 ms, average 2 | 0..4 ms, average 2 without arrival alignment (the phase is set by the first send and holds); about 0.1 ms measured with it, see "Arrival alignment" |

The STATS wait field excludes superseded frames, so it stays around 2 ms without alignment and does
not show the gain; the gain is the report rate: `1000 / accepted` is the average gap, and a state
change waits half of it on average. At a gap below the input period (1..3 ms) every frame is sent on
arrival and the wait drops to the UART and scheduling time (well under 1 ms); the Bluetooth link,
not this code, is then the limit, which the hardware test settles (below). With the phase locked
to the gap end, the best case is 2 ms average / 4 ms worst, the worst case 6 / 8 (the average over
phases is 4).

## Runtime CONFIG (PROTOCOL.md 0x13)

The PC sends `key (u8), value (u16 LE)`. The firmware validates it, applies it at once (key 0x04
also on the live link, through the BTC task), saves it to NVS (written by the manager task, never on
the UART or send task) and answers with a LOG line: `cfg 0x01=12`, or `cfg 0x05 rejected` when the
key is unknown or the value out of range (nothing changes). Values load at boot; a stored value that is
out of range falls back to its default. Defaults live in `procon-fw-core` `tunables.rs` (`PROCON_CFG_*`, overridable at build time); a key never set
follows the default of the running build.

| Key | Meaning | Range | Default |
|---|---|---|---|
| 0x01 | min gap between 0x30 reports, ms | 1..100 | 6 |
| 0x02 | send mode: 0 fixed cadence of the min gap, 1 on INPUT arrival (rate-limited by the gap, keep-alive) | 0..1 | 1 |
| 0x03 | gyro scaling: 0 none, 1 elapsed/15 only above 15 ms, 2 always elapsed/15 | 0..2 | 2 |
| 0x04 | sniff: 0 stay active (sniff is accepted while the link comes up, then refused once streaming starts, and again after every reconnection), 1 keep the sniff the Switch asks for, 2 auto (as 0 until the Switch needs the air time, then as 1; "Power saving auto"); applied at once to the live link (BTC task) | 0..2 | 2 (0 before 0.5.1) |
| 0xFF | reset every key to its default (value ignored); also forgets the NVS copies | | |

Cross-task access: every setting is its own atomic 32-bit word, written by the RX task and read
lock-free by the send, status and Bluetooth tasks.

Gyro scaling mode 2 is an assumption: the 3 IMU samples in a report always span 15 ms, the Switch
integrates 15 ms of motion per report, so at a 6 to 8 ms gap an unscaled report would count the
rotation almost twice. If rotation reads too small or too large on hardware, try modes 0 and 1.

## Reading STATS (PROTOCOL.md 0x23)

One frame per second while STATUS is 3 or 4 (26 bytes), 13 u16 values over the last second:

| Field | Meaning and what to look for |
|---|---|
| accepted | 0x30 reports the stack accepted (send-report event OK). The average gap is `1000 / accepted` ms |
| refused | 0x30 reports refused or congested. Any steady non-zero value means the link cannot take this rate: raise the gap |
| inputs | INPUT frames received (about 250 for a Scuf Omega in PS5 mode; if lower, the serial link or the PC is the limit) |
| wait avg / max, us | INPUT arrival (last byte parsed) to the send call of the first 0x30 that carries it. Superseded frames are not counted. Grows with the gap; above one input period (4000 us) means the send task is late. With arrival alignment the average should sit well under 1 ms |
| enqueue avg / max, us (offsets 10 / 12) | send call to `ESP_HIDD_SEND_REPORT_EVT`: the stack's enqueue time into L2CAP, not air transmission. A max that climbs to several milliseconds means the queue backs up. The call and the event are paired by order only (the stack gives no call id), so the figure is approximate; the pairing is dropped for an event of the other kind (0x21 reply versus 0x30), and restarts clean at every connection. Whether an event is a 0x30 report is read from the event's report id, so a refused 0x21 reply never counts as a refused stream report |
| sniff interval | 0.625 ms slots, 0 = active mode. Non-zero means the link is in sniff mode: reports can only go out at the anchor points of that interval |
| gap, mode, gyro, allow sniff | the current CONFIG values (echo, to confirm a change took) |
| effective gap, ms (offset 24) | the gap in use after congestion back-off. Equal to the gap above when there is no back-off; larger for about 0.4 s per halving after a spell of refusals |

Find the limit by raising the rate until `refused` becomes non-zero or the enqueue max
grows, then step back: change key 0x01 (for example 15, 12, 10, 8, 6, 4), watch two or three STATS
frames each, and keep the lowest gap with `refused` at 0.

### Measured on a Switch 2 (active link, `sniff=0`; auto behaves like it while the Switch asks for 8 slots)

| Setting | Reports a second | Refused | Notes |
|---|---|---|---|
| sniff allowed (15 ms interval), gap 8 | 60 to 66 | 2 a second, gap backs off to 16 or 32 ms | the Switch's own 24-slot sniff caps the rate at one report per anchor |
| active, gap 8 | 114 | 0 | the arrival alignment waits a frame now and then |
| active, gap 6 (default) | 125.0 (124 to 126) over 298 s | 0, no back-off, no drop | wait 0.06 to 0.15 ms, enqueue 1.9 ms average, 4 to 6 ms in the worst second |
| active, gap 4 | 186 on average (133 to 209) | about 0.5 a second, back-off 20% of the time | each refusal pauses 45 ms; not stable enough to be the default |
| active, gap 2 | about 190 | 1 to 2 a second | the link, not the code, is the limit |

## Sniff mode

Bluedroid's HID device power-management table (`bta_dm_cfg.c`, entry HD) asks for sniff on its own:
after every report it calls the "busy" action (sniff with 10..18 slots = 6.25..11.25 ms) and, when
idle, 30..54 slots (18.75..33.75 ms). The Switch asks for it too (its own request at link-up: 24
slots = 15 ms). In sniff mode the controller transmits only at the anchor points of the interval,
which puts a floor of up to the interval under the send latency regardless of the gap above: at 15 ms
the Switch 2 link carries about 65 reports a second, with about 2 refused a second.

How sniff is refused, and why the default policy alone is not enough:

- `BTM_SetDefaultLinkPolicy` (the tunable `PROCON_LINK_POLICY_NO_SNIFF`) only changes the policy the
  controller gets when an ACL link is created. Bluedroid's HID power manager (`bta_hd_act.c` busy /
  idle after every report, `bta_dm_cfg.c` SNIFF5) decides from a different value, BTA's own per-peer
  `link_policy` (`bta_dm_pm_set_mode` checks `p_peer_device->link_policy & HCI_ENABLE_SNIFF_MODE`),
  which is copied from BTA's own default when the link comes up and which `BTM_SetDefaultLinkPolicy`
  never touches. So sniff requests kept being made, and a refusal at the controller never reached BTA.
- With CONFIG key 0x04 = 0, once streaming has started (`handshake done` in the LOG; a BTC-task
  message, never core 1) the firmware calls `bta_sys_clear_policy(BTA_ID_HD, HCI_ENABLE_SNIFF_MODE |
  HCI_ENABLE_PARK_MODE | HCI_ENABLE_HOLD_MODE, peer)`. That edits BTA's per-peer record, writes it to
  the controller (HCI Write Link Policy Settings, so the Switch's own sniff requests are refused too)
  and is meant to wake a link that is already in sniff. With key 0x04 = 1 it calls `bta_sys_set_policy`
  with the same bits. The call lives in `components/procon_bt_shim/bt_shim.c`, the only file built with the bt component's
  private include directories (see its `CMakeLists.txt`): real prototypes, `BTA_ID_HD` (20) from the
  stack's header.
- **Why not from the start of the link: the Switch 2 insists on sniff at link set-up.** With the
  policy cleared at `ESP_HIDD_OPEN_EVT` (or sniff refused in the default policy) the Switch 2
  terminated the link about 100 ms after the HID channels opened (HCI reason 0x13), on every
  attempt, for ever. Cleared later, on the live link, it does not mind: it entered sniff once at
  link-up (24 slots = 15 ms, its own request), left it when we cleared the policy, and did not ask
  again in a 5-minute test. So sniff is always allowed while the link comes up, and key 0x04 = 0
  means "active once streaming runs". The handshake (about 16 subcommands) therefore runs in sniff,
  about 1 s.
- **BTM may not wake the link.** `bta_dm_policy_cback` wakes the link through `BTM_SetPowerMode`,
  and BTM's power-mode state machine keeps a global "command pending" marker
  (`btm_cb.pm_pend_link_hdl`) that stayed set on the live link from the second connection of a run on
  (the STATS sniff interval then stayed at 24 slots although the policy was cleared; measured in
  about half of the reconnections). Every power command is then stored behind it for ever. The marker is global
  and BTM clears it only when the status event of the command finds the record of the link it went to
  (`btm_pm_proc_cmd_status` returns early when that link is gone), so a command in flight when its link died
  leaves that link's handle behind: the 0.5.0 logs of a Switch 2 read `pm: acl 0x80 state 0x82 interval 8, power
  command pending on 0x81` (state 0x82 = sniff, command stored; the ACL handles alternate 0x80 / 0x81 and 0x81
  was the link before). `shim_force_active` drops the marker when it is the live link's or names a link that no
  longer exists (0.5.1; before, only the first case). The
  firmware checks every 200 ms (manager task): while sniff is refused and STATS shows a sniff
  interval, it clears the policy again, drops the stale marker and sends HCI Exit_Sniff_Mode itself
  (`shim_force_active`); the controller's mode-change event then updates BTM. In every test one
  retry was enough. The LOG says `sniff N slots although refused: clearing the link policy again (try
  K)` and `pm: acl 0x.. state 0x.. interval N, power command pending on 0x..`.
- A CONFIG change of key 0x04 (or 0xFF) while connected is posted to the BTC task with
  `btc_transfer_context(BTC_PID_ALARM, btc_alarm_args_t)`, the stack's own "run this callback in the
  BTC context" message (`btc_alarm_handler`), and applies the default policy and the live link there.
  If the message cannot be queued, a LOG line says so and the change applies at the next OPEN.
- `BTM_SetDefaultLinkPolicy` is kept (from the BTC task) but now always writes the policy that allows
  sniff (`PROCON_LINK_POLICY_DEFAULT`); `PROCON_LINK_POLICY_NO_SNIFF` is no longer used.
- If sniff is entered after the policy was cleared on that link, the LOG says `... sniff entered
  although cleared on this link: the Switch forced it`. It is a heuristic: a sniff entry that
  happened just before the clear but is reported after it would be labelled the same.
- `ESP_BT_GAP_MODE_CHG_EVT` gives the current mode and interval, shown in STATS (sniff interval).
  Sniff entries are counted per connection and logged once per second, only when the count changed
  (`link mode: N sniff entries (+d), now sniff X slots` / `now active`): no per-event line, no limit.
  The first sniff entry of a connection, if it comes before streaming starts, holds the reports for
  `PROCON_SNIFF_PAUSE_MS` (250 ms); the LOG line `sniff pause over: reports held N ms` reports how
  long it really was. Later entries do not hold anything.

## Power saving auto (key 0x04 = 2, since 0.5.1)

Seen with firmware 0.5.0 (key 0x04 = 0) on a Switch 2 while Bluetooth audio (headphones) was connected to the console: the
Switch asked for a 24-slot (15 ms) sniff instead of its usual 8 slots (5 ms), the firmware refused it, and the Switch ended the
link (`acl disconnected, reason 0x113`) 2 to 33 s later (11 of 12 within 9 s), every time, and again after every reconnection, for as long as the
audio played (12 of 12 links with a 24-slot sniff; 8-slot links held for minutes and hours before the audio, and 7 of 7 ended within 3 to
5 s while it played, between the 24-slot ones). Key 0x04 = 1 held the link, at the price of the sniff rate (about 65 reports a second).

Auto accepts what the Switch needs and keeps the full rate the rest of the time (`app/crates/procon-fw-core/src/bridge/sniff.rs`):

1. While streaming, a sniff of `PROCON_SNIFF_AUTO_MIN_SLOTS` (16, 10 ms) slots or more is accepted for the rest of that link: the
   policy is not cleared (or is allowed again), the manager's enforcer does not run and no Exit_Sniff_Mode is sent. LOG `sniff 24
   slots: the Switch needs the air time (Bluetooth audio?), accepted (power saving auto)`. A shorter sniff is refused as with key
   0x04 = 0.
2. Safety net for links that ask for a short sniff while the audio plays: a link the Switch ends with 0x113 within
   `PROCON_SNIFF_DROP_WINDOW_MS` (10 s) of a refused sniff counts (LOG `the Switch ended the link N ms after sniff was refused (1
   of 2)`); `PROCON_SNIFF_STRIKES` (2) of them within `PROCON_SNIFF_STRIKE_SPAN_MS` (60 s) and sniff is accepted on every following
   link, long or short (LOG `sniff accepted on the next links: ...`). RAM only: standby, a CONFIG of key 0x04 or 0xFF, a restart,
   or a learned link that ran active while streaming for `PROCON_SNIFF_ACTIVE_HOLD_MS` (30 s) forget it (LOG `power saving auto:
   sniff refused again (...)`).
3. When the Switch leaves sniff (the audio stopped) the link runs active again, nothing forces it back: LOG `link active again: full
   report rate`.

4. A link in sniff carries one report per sniff interval at most: while it sniffs, and for `PROCON_SNIFF_PACE_HOLD_MS` (1 s) after it left,
   the report gap is at least the interval (15 ms at 24 slots; 8 slots is below the 6 ms minimum). Key 0 never paces.
5. With sniff allowed (keys 1 and 2, not refused on the link) Bluedroid's own power manager is kept out of the link's mode changes
   (`shim_pm_quiet`, LOG `pm: sniff is left to the Switch, our power manager makes no mode change (key 0x04 = 2)`). Why: BTA's HID device
   profile calls `bta_sys_busy` and `bta_sys_idle` for every report (`bta_hd_send_report_act`), and the HD row of `bta_dm_pm_spec`
   (`bta_dm_cfg.c`, const) answers busy with a 10..18 slot sniff request with no delay. `BTM_SetPowerMode` wakes a link whose interval is
   above 18 (the Switch's 24) to do it (`btm_pm_snd_md_req`, "needs to wake, then sleep") and sniffs again, while the Switch negotiates its
   own: mode changes crossing on the air with ACL data queued. All five stuck links of 2026-12-02 (BTM state SNIFF or PENDING|STORED
   0x85, `l2cap: controller window 0 of 9 buffers, 9 in flight of quota 9`) came 1 to 2 s after a 24-slot sniff and two more sniff entries
   (`link mode: 3 sniff entries (+2), now active`); the 18-slot sniffs in the same logs are BTA's own request (the Switch asks 24 or 8).
   `bta_dm_pm_set_mode` (`bta_dm_pm.c:631`) ignores its request when BTA's own per-peer policy has no sniff bit, so the shim clears sniff and
   park there and writes the policy with sniff to the controller (`BTM_SetLinkPolicy`): the Switch's sniff requests are accepted, ours are never
   made. The pm tables are `const` (flash), the per-peer record is the only handle.
6. A CONFIG that makes auto the key judges a link that already sniffs 16 slots or more at once.
7. A stuck link whose controller holds all its ACL buffers (`l2cap: controller window 0 ..., N in flight of quota N`) is restarted at 2.5 s
   (LOG `watchdog: no report accepted for 2500 ms, the controller returns no packet: restarting the firmware`): the HCI disconnect of
   the old stage was never answered, five times of five.

Expect on a link in sniff 24 slots about 65 reports a second and few or no `send refused (status 1 reason 8)` bursts (the pace keeps the
controller's buffers empty). The `link mode: N sniff entries` line should no longer show +2 or more within a second right after
streaming starts.
## If the link congests

Symptoms: `refused` in STATS keeps going up, `send refused (status .. reason ..), gap now N ms` in
the LOG, the Switch drops the controller a few seconds after the handshake, `acl disconnected`
lines. Try, in order, each for a minute of play:

1. Raise the gap: key 0x01 = 8, 10, then 12 or 15 (a real Pro Controller sends every 15 ms).
2. Switch to the fixed cadence: key 0x02 = 0 (steadier spacing than on-arrival).
3. If the link is in sniff (STATS sniff interval not 0) although key 0x04 = 0, see "Sniff mode"; with
   sniff allowed (key 0x04 = 1), or auto (2) and a Switch that asked for a long sniff, use a gap near the sniff interval.
4. Only then change the build: `PROCON_BT_TX_POWER_MAX=5` (`ESP_PWR_LVL_P3`; 7 is +9 dBm), a longer
   `PROCON_SEND_BACKOFF_MS=...` (environment variables of `cargo build`).

If STATS shows `rep 0` with the link up, read "Connected but nothing works" instead.

Key 0xFF returns to the defaults.

### Not changed (candidates, not clearly safe)

- **L2CAP flush timeout.** `HID_DEV_FLUSH_TO` is 0xFFFF in `bt_target.h`: the interrupt channel
  asks for a reliable link (no flush), so a report that fails to get through is retried, not
  dropped, and a stale report can delay the next one. A short flush timeout would drop stale
  reports instead. It is a stack compile-time define (needs an ESP-IDF build of the `bt` component
  with a different value), and pokeldn's congestion reports suggest dropping reports is not free,
  so it is left for a measured follow-up.
- **HID interrupt QoS.** `esp_bt_hid_device_register_app` gets all-zero QoS structures (as
  BlueCubeMod); the stack then does not request a QoS of its own. Left alone.
- **UART interrupt in IRAM** (`CONFIG_UART_ISR_IN_IRAM`): a flash write (the NVS save after a
  CONFIG) disables the flash cache for a few ms; during that time the UART interrupt is delayed and
  a 128-byte hardware FIFO holds about 1.4 ms at 921600 baud, so one INPUT frame may be lost and the
  parser resyncs on the next one (4 ms later). Harmless for a setting change; enabling the option
  needs an `sdkconfig.defaults` change.

## Known limitations

Most of these are the things a hardware session must check.

1. **Little tested on a real Switch.** Pairing, the handshake, streaming 0x30, the reconnection of
   the bonded console after a reset or a drop (the ESP32 pages the Switch; the Switch never paged the
   bonded ESP32 in a 20 s test, only when a fresh pairing was open) and five-minute runs were done on
   a Switch 2; the rest comes from the reference implementations below plus ESP-IDF source reading.
   Build, host tests (the ported Unity cases of parser, CRC, report logic, SPI image, config rules, send pacing and
   back-off and alignment, STATS, stuck-link watchdog and INFO packing, the stored output of the C modules, and the
   simulation of the whole bridge core, all in `procon-fw-core` / `procon-protocol`; the ESP-IDF glue in
   `firmware/src` is build-checked only) and static review are the rest. Not verified:
   input accuracy and gyro in a game, long play, sleep and wake, the Switch leaving sniff (cause 2 in
   "Connected but nothing works") with the default active link.
2. **Switch 2 compatibility is shown for pairing, handshake, streaming and reconnection.** It was
   unproven before: nxbt and pcble2gamepad (Classic HID, Pro Controller) are reported working on a
   Switch 2, but through Linux/BlueZ, and no source found tests a classic ESP32 on one (pokeldn:
   "unmeasured"; HOJA targets Switch 1 behaviour). The first hardware run found the pairing drop
   described under "Pairs, then drops at once" (the BIAS re-authentication of this Bluedroid), now
   fixed, and it accepted the CoD with the limited bit set together with a general inquiry response.
   The Switch 2 also paged and authenticated at once with the Nintendo OUI address. Remaining risks:
   - The Class of Device must be exactly `0x002508`, and the device must still answer a *general*
     inquiry. Both at once is not what Bluedroid offers. Its *limited* discoverable mode keeps the
     CoD bit 0x2000 but writes two inquiry access codes (LIAC, GIAC), and the ESP32 controller
     supports only one (HCI Read Number of Supported IAC = 1): it keeps the first, the LIAC, so a
     general inquiry (Windows, phones, any plain scan) never hears the device. Measured:
     `hci 0x0C39 status 0x00: 01 00 8B 9E` (one LAP, `9E8B00` = LIAC) and no PC scan found it.
     This firmware therefore uses *general* discoverable mode (one LAP, `33 8B 9E` = GIAC) and
     sets the 0x2000 bit in the CoD itself, which Bluedroid clears at every mode change
     (`btm_inq.c`, `BTM_SetDiscoverability`): the bridge core's `CodEnforcer` (`procon-fw-core` `bridge`) compares the BTM CoD
     every 200 ms, rewrites it, then cycles HCI Write Scan Enable (0, then the old value) because the
     controller copies the CoD into its inquiry responses only when scanning goes from off to on
     (measured: the PC read `0x000508` until the cycle was added, then `0x002508`). The LOG shows
     `cod 0x000508 -> 0x002508`, `class of device 0x002508` and the controller's own answers
     (`hci 0x0C19` scan enable `03`, `0x0C39` IAC list, `0x0C23` CoD `08 25 00`). The Switch 2
     accepts a CoD with the limited bit but a general inquiry response.
   - The BD address uses a Nintendo OUI. nxbt found newer Switch OS versions check for it.
   - A Switch 2 can wedge and refuse pairing with everything: power-cycle it.
   - A Switch cannot be woken from sleep by this device (a real controller uses Broadcom fast
     connect; not available on the ESP32). A Switch 2 that ran out of battery and was recharged paged
     nothing until it was switched on; the ESP32 then reconnected by itself.
3. **Report cadence.** The default min gap is 6 ms: with 250 Hz INPUT frames that is one report per
   second frame, 125 a second, none refused over 5 minutes on a Switch 2 with an active link (HOJA's
   ESP32 firmware uses 8 ms; BlueCubeMod and real controllers run about 15 ms / 66 Hz; dekuNukem lists
   120 Hz for the Pro Controller). pokeldn, which uses the same Bluedroid stack, reports that 15 ms
   made the Switch Lite drop the link within 20 s of the player lights and settled on "on change,
   otherwise every 100 ms". This firmware backs off when Bluedroid refuses a send (45 ms pause per
   refusal; the gap doubles at most once per 200 ms window, up to 100 ms, and halves after 400 ms
   without a refusal, see "Congestion back-off"; the gyro is scaled by elapsed time / 15 meanwhile so
   the Switch's integrated rotation stays right) and pauses 250 ms at the first sniff entry before
   streaming starts (the gyro of the next report covers the pause, up to 100 ms). If the link still
   drops after the handshake, change the gap at run time (CONFIG key 0x01, see "If the link
   congests") or set `PROCON_CFG_MIN_GAP_MS=30` (build environment) as the new default. Watch the `acl disconnected,
   reason 0x..` log lines. A gap of 4 ms gives about 190 a second on average but 0.5 refusals a second.
4. **Sniff mode.** Bluedroid's HID device power-management table requests sniff on its own after
   each report; the Switch 2 requires it at link set-up and tolerates its removal afterwards (see
   "Sniff mode"). CONFIG key 0x04 = 0 (default) makes the link active once streaming runs. The BTA
   calls from the BTC task race with BTA's own work in the BTU task in principle; no problem was
   seen in several dozen reconnections.
5. **SDP record.** Bluedroid builds the HID SDP record itself. Attributes it fixes differ from a
   genuine Pro Controller (remote wake, boot device, normally connectable, no supervision timeout
   attribute). The Switch is not known to read them (nxbt, the BTstack emulator and pokeldn all
   pair without matching them).
6. **Connection reset trap.** If a report send races a disconnect, the Bluedroid HID layer can be
   left in "connecting" and refuses every new connect (BUSY). The firmware counts these and
   restarts itself after 5 BUSY results in a row (any other connect result resets the count). The
   stuck-link watchdog is the same kind of safety net for a link that is up but silent.
7. **Input report modes.** Only the standard full report 0x30 is generated. If the Switch selects
   0x3F (simple) or 0x31 (NFC/IR) in subcommand 0x03 it is acknowledged but reports stay 0x30.
   The Switch selects 0x30 in every trace seen.
8. **Subcommands that are best effort:** 0x01 (USB pairing flow, no real LTK), 0x11/0x12 (SPI write
   and erase are refused with "write protected", so the Switch's own stick calibration screen cannot
   store anything), 0x42/0x43 (IMU registers), 0x50 (voltage), NFC/IR 0x21 reports "MCU not
   initialised".
9. **Single host.** The Bluedroid HID device is a virtual cable to one host. Pairing another
   console needs COMMAND 0x01 first.
10. **No LEDs, no buttons, no battery.** The Switch's player light and HOME light commands are
    acknowledged and ignored. Battery is always reported full.
11. **Fabricated serial number.** `PROCON_SPI_SERIAL=0` serves "no serial" (0xFF) instead, as nxbt,
    HOJA and pokeldn do.
12. **Fixed IMU/stick units.** Values are passed through (apart from the report order and the
    gyro interval scaling above); the PC side must produce Switch-native units (PROTOCOL.md). The
    factory IMU calibration served has origins 0, accel coefficient 0x4000 and gyro coefficient
    0x343B, so the Switch converts with 4096 LSB per G and 13371/936 (about 14.28) LSB per deg/s.
    Subcommand 0x41 (IMU sensitivity) is acknowledged but ignored: those scales stay fixed,
    whatever range the Switch asks for. Nonzero origins would show up as constant gyro drift
    (the earlier captured values gave 1.75-2.5 deg/s), hence zero.

## Where the logic lives (the C firmware's modules)

The C firmware (removed in 0.4.0; `git show d7ca66d:firmware/src/<file>`) kept its logic in these files. The
Rust firmware has them in the host-tested crate [procon-fw-core](../app/crates/procon-fw-core) and in `procon-protocol`:

| C file | Now |
|---|---|
| `protocol.h`, `crc8.[ch]`, `frame_parser.[ch]`, `info.[ch]` | `procon-protocol` (`esp_parser`, `info`, CRC) |
| `config.h` | `procon-fw-core` `tunables.rs` |
| `rt_config.[ch]`, `settings.[ch]` | `procon-fw-core` `rtcfg.rs`, `settings.rs`; NVS in `src/platform/espidf/nvs_store.rs` |
| `spi_image.[ch]`, `pro_report.[ch]` | `procon-fw-core` `spi_image.rs`, `report.rs` |
| `pace.[ch]` | `procon-fw-core` `pace.rs` |
| `bridge_stats.[ch]`, `link_watch.[ch]` | `procon-fw-core` `stats.rs`, `watch.rs` |
| `bt_hid.c` | `procon-fw-core` `bridge/` (decisions), `src/bt/bluedroid/` (the stack) |
| `bt_btc.[ch]` | `components/procon_bt_shim/bt_shim.c` |
| `link.[ch]`, `main.c` | `src/link.rs`, `src/main.rs` |
| `debug_log.[ch]`, `sdkconfig.debug` | `src/debug_log.rs`, `components/procon_bt_shim/debug_hook.c`, `sdkconfig.debug` |
| Unity tests in `test/` | `procon-fw-core` and `procon-protocol` tests, mapped in `procon-fw-core/UNITY_MAP.md`; the stored C output in `tests/golden/c_parity_*.json` |

Tools: `../tools/bt_inquiry.py` (PC-side Bluetooth inquiry check, Windows, ctypes) and
`../app/crates/bridge-core/examples/procon_input.rs` (scripted INPUT source for hardware tests, no gamepad).

## References and licenses

Written from protocol knowledge; no third-party source code was copied. Byte tables that are
facts of the protocol (the HID report descriptor, SPI stick/IMU parameters)
match the references below.

| Source | License | Used for |
|---|---|---|
| dekuNukem/Nintendo_Switch_Reverse_Engineering (`bluetooth_hid_notes.md`, `bluetooth_hid_subcommands_notes.md`, `spi_flash_notes.md`) | none stated in the repository (documentation only; used as a reference for facts, nothing copied) | report/subcommand/SPI formats |
| Brikwerk/nxbt | MIT | SDP record and descriptor bytes, subcommand replies, pairing pitfalls, Switch 2 notes |
| NathanReeves/BlueCubeMod | Apache-2.0 | ESP32 Bluedroid flow (device name, CoD 0x002508, MAC via base MAC, reply layout) |
| HandHeldLegend/HOJA-ESP32-Baseband | none stated in the repository (read only for behaviour: 170-byte descriptor with a 9-byte output 0x10, 8 ms cadence, base MAC minus 2) | cross-check |
| mart1nro/joycontrol (original of mzyy94's fork) | GPL-3.0 | concepts only; no code taken. Do not copy from it into this project without relicensing |
| cajunpanda/bluetooth-nes-advantage `docs/switch_pro_protocol.md` | MIT | Switch 2 CoD requirement, handshake order, sniff behaviour, Switch 2 wedge note |
| decryptu/pokeldn `hardware_pad` page | AGPL-3.0 | read only for measured Bluedroid behaviour (15 ms congestion, back-off times); no code |
| wozt/pcble2gamepad | GPL-3.0 | read only for the Switch 2 validation status; no code |
| ESP-IDF | Apache-2.0 | the framework |
