# firmware-rs: the Rust firmware

The ESP32 firmware rewritten in Rust on ESP-IDF v5.5.3 (`std`, esp-idf-sys, esp-idf-hal, esp-idf-svc). The design
is [docs/V2-DESIGN.md](../docs/V2-DESIGN.md) part A; the protocol is [docs/PROTOCOL.md](../docs/PROTOCOL.md).

**Status: functionally complete, not yet run on hardware.** The firmware is the bridge state machine of
[procon-fw-core](../app/crates/procon-fw-core) (the logic of the C firmware's `bt_hid.c`, host-tested) on a
platform of ESP-IDF, Bluedroid and the C shim: the boot sequence, the UART link, the Bluetooth bring-up, the HID
device and GAP callbacks, the send, manager and status tasks, NVS, the panic hook and the debug build. It builds in
both variants, but nothing has run on a chip yet: the first run is the hardware parity checklist (V2-DESIGN work
packages 15 and 16, [HW-PARITY-INPUTS.md](HW-PARITY-INPUTS.md)). The shipped firmware is still the C one in
[firmware/](../firmware/README.md); nothing here is bundled in the app.

## Layout

```
Cargo.toml  Cargo.lock  rust-toolchain.toml  build.rs
.cargo/config.toml         target, linker, IDF version, env
.cargo/debug-log.toml      the debug-log build (own sdkconfig layer and target dir)
sdkconfig.defaults         copy of the C firmware's, plus the Rust additions (checked in CI)
sdkconfig.debug            the debug layer
components/procon_bt_shim/ the C shim: Bluedroid's private structs and the esp_log hook (see below)
scripts/images.sh          the three flash images, their checks and build.json
scripts/check_sdkconfig.py sdkconfig parity with the C firmware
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
| ESP-IDF | v5.5.3 (pinned: the release of the C firmware's PlatformIO build; v5.5.6 is newer, an IDF upgrade is a separate, hardware-tested change) | `~/.espressif/esp-idf/v5.5.3` | 0.6 GB |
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
cd firmware-rs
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
  [procon-fw-core](../app/crates/procon-fw-core/src/tunables.rs) (the `config.h` values of the C firmware), range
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
| `firmware.bin` | `espflash save-image --chip esp32 --flash-size 4mb --flash-mode dio --flash-freq 40mhz` on the ELF | header bytes 2..3 (`02 20`) equal the board file's and the C firmware's; fits the app partition (0x180000), warns above the 1,100,000 byte budget |
| `partitions.bin` | `espflash partition-table ../boards/<id>/partitions.csv --to-binary` | sha256 `a11982a2601a607baadac94c0f21fdb7fdbf910249ed5ba58af40be62c2ee98a`, the C firmware's |
| `bootloader.bin` | the one esp-idf-sys built for **this** build: cargo names it (`cargo build --message-format=json`, the `out_dir` of esp-idf-sys, read by `scripts/idf_out_dir.py`), never a glob: a target directory can hold several IDF builds (an older opt-level, a restored CI cache). The script fails when cargo names none or two, and when its own `cargo build` would have rebuilt the firmware | fits before the partition table (0x7000); names ESP-IDF v5.5.3 |

The script needs a bash (Linux, WSL, Git Bash), `espflash`, `cargo` (the esp environment), and Python 3.11 or newer.
`scripts/prune_idf_builds.sh <target-dir> -- <cargo args>` deletes the IDF builds the current one does not use (CI runs it
before the cache is saved). The debug-log build is its own
artifact (`build.json` has `"debug": true`) and is never bundled in the app.

## Flash

Use the app's *Flash from file* with the folder of the three images, or its `flash_cli` example (the checked path: it
refuses an image that does not fit the board, keeps the `nvs` range and verifies). There is no cargo `runner`: `cargo
run` would let espflash write its own default bootloader and partition table. Never use `--monitor`: UART0 carries the
binary protocol, and the IDF console is off (`CONFIG_ESP_CONSOLE_NONE`).

```bash
# from app/: the example of crates/firmware-flash (--dry-run prints the plan and writes nothing)
cargo run -p firmware-flash --example flash_cli -- --port COM5 --dir ../firmware-rs/out/esp32-devkit

# or by hand
espflash write-bin --baud 460800 0x1000 out/esp32-devkit/bootloader.bin
espflash write-bin --baud 460800 0x8000 out/esp32-devkit/partitions.bin
espflash write-bin --baud 460800 0x10000 out/esp32-devkit/firmware.bin
```

Do not erase the `nvs` partition: it holds the Switch pairing and the settings, and the Rust firmware reads the
same keys as the C one. The first hardware run is a separate step (V2-DESIGN work packages 15 and 16).

## The C shim

`components/procon_bt_shim` is one ESP-IDF component, registered with esp-idf-sys through
`[[package.metadata.esp-idf-sys.extra_components]]` in `Cargo.toml`. It holds what cannot be written safely in Rust:
`bt_shim.c` (the C firmware's `bt_btc.c` with a `shim_` prefix, logic unchanged: it reads Bluedroid's private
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

`sdkconfig.defaults` copies the C firmware's `firmware/sdkconfig.defaults` so Bluedroid, NVS and the bootloader behave
the same. `python -I scripts/check_sdkconfig.py` (from the repository root; CI runs it) lists the differences it
allows and why: the two stack sizes (main task 8192, BTC task 6144, because Rust formatting needs more stack than
`vsnprintf`; in the debug layer BTC is 8192 against the C debug build's 6144, the same 2048 for the trace on top of
each normal stack), the missing partition-table lines (the table is produced from `boards/<id>/partitions.csv`, the
app reads it from flash), and two Rust additions. esp-idf-sys builds with the IDF's single-app table, which only
matters for `idf.py size`, never run here.

The defaults files do not say everything the IDF ends up with, so `python -I scripts/check_sdkconfig.py --generated
<esp-idf-sys out dir>/sdkconfig --c-generated firmware/sdkconfig.esp32dev` also compares the two full generated
files (CI runs it with the sdkconfig that the C build job uploads; for a debug build use
`firmware/sdkconfig.esp32debug`). Every difference must be in `GENERATED_ALLOWED` with a reason, and a few Rust values
are required outright. One of them is `CONFIG_COMPILER_OPTIMIZATION_DEBUG=y`: the IDF's C code is built `-Og` as in the
C firmware. esp-idf-sys derives that from the opt-level of its own package, so `Cargo.toml` sets
`[profile.release.package.esp-idf-sys] opt-level = 1` (with `"s"` it would be `-Os`); the Rust code stays `"s"`.

## CI

Job `firmware-rs-build` of [ci.yml](../.github/workflows/ci.yml), one run per board of `boards ... matrix`:
sdkconfig parity (the defaults files, then the generated files against the C build's, which the job `firmware-build`
uploads: the job `needs` it), the `unsafe` check, build, clippy, fmt, the images and their checks, the debug-log build
and images, the tunables checks, and last the pruning of stale IDF builds. Artifacts: `firmware-<board>` and
`firmware-<board>-debug-log` (the `stage` example reads their `build.json`). The job `app-stage-rust` stages the
Rust artifacts into a temporary bundle and checks it; it is a job of its own so that this one never delays
`app-windows`.

- Cache: `~/.rustup/toolchains/esp`, the three tools, `~/.espressif/{esp-idf,tools,python_env}` (not `dist`, the
  download archives), `firmware-rs/target` and `target-debuglog`. Key: board, the pinned versions, and the hash of
  `Cargo.lock`, `sdkconfig.*` and `components/**` (not `boards/**`: the board files do not enter the IDF build); a
  change of any of them still restores the previous cache and rebuilds only what changed. The step "Prune stale IDF
  builds" runs before the cache is saved and deletes every esp-idf-sys build directory but the current one, so a
  cache does not grow by one IDF build (about 250 MB) per key.
- Cold run (empty cache): installing the tools, the esp toolchain and the IDF with its tools, then two IDF
  compiles: plan for about 30 to 40 minutes. Warm run (hit): a few minutes.
- The size gate fails above the app partition (1,572,864 bytes) and warns above the 1,100,000 byte budget.

## Behaviour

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

