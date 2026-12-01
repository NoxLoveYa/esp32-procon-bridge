# Contributing

Thanks for helping. This project is **experimental**: the code is unit tested on a host but has not
been verified on a real Switch 2. The most valuable contribution right now is a **hardware test
report**, then fixes that come out of one.

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md). Contributions are
licensed under the [GPL-3.0](LICENSE), like the rest of the project.

## Layout

```
app/        Procon Bridge desktop app (Tauri 2, Rust crates + React front-end), tests next to the code
pc/         Python 3.12 reference bridge (HID -> serial) and golden-vector oracle, tests in pc/tests
firmware/   ESP-IDF firmware (PlatformIO), host tests in firmware/test
docs/       PROTOCOL.md (serial contract), LATENCY.md (hardware test plan), ARCHITECTURE.md,
            APP-DESIGN.md (app design), RELEASE.md (how a release is built)
tools/      Small helper scripts (scripted INPUT source, Bluetooth inquiry check, markdown link check)
```

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) first: it says where to change what.

## Dev setup

### Desktop app (`app/`)

Needs Windows, Rust 1.95 or newer (MSVC toolchain) and Node.js 22. Everything below runs from `app/`; the
full guide is [app/README.md](app/README.md).

```
npm ci
npm run typecheck && npm test && npm run build        # front-end; build writes dist/, needed by src-tauri
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run dev                                           # http://localhost:1422/?mock: the UI on a fake backend
```

No hardware is needed for any of it. The Rust crates `procon-protocol`, `bridge-core` and `firmware-flash` build
and test on Linux too (`libudev-dev` and `pkg-config` are needed there); `src-tauri` only builds on Windows.
Embedding the firmware in a local build is optional: `.\scripts\stage-firmware.ps1 -From ..\firmware\.pio\build\esp32dev`.

**The golden rule.** The Rust port must give the same bytes as the Python in `pc/`, and the JSON files under
`app/crates/*/tests/golden/` are what ties them together. When you change behaviour that exists on both sides
(protocol, conversion, IMU, rumble, latency statistics), change the Python first, regenerate the goldens
(`python -I app/tools/golden/gen_protocol.py`, `gen_convert.py`, `gen_stats.py`), review the diff, and make the Rust
tests pass again. Commit the regenerated JSON in the same pull request. Never edit a golden file by hand and
never relax a Rust test to make it pass. CI regenerates and compares (`golden-drift`).

The app version is in five files; change it only with `node scripts/version.mjs set <version>` (see
[docs/RELEASE.md](docs/RELEASE.md)).

### Python reference bridge (`pc/`)

```
python -m venv .venv
.venv/bin/pip install -r pc/requirements.txt pytest      # Windows: .venv\Scripts\pip
python -m pytest pc
```

The tests need no hardware, no HID device and no serial port: they use a fake HID device and a
virtual clock. `hidapi` is only imported when the app runs against a real device.

### Firmware (`firmware/`)

```
pip install platformio
cd firmware
pio test -e native      # host unit tests; needs gcc on PATH
pio run -e esp32dev     # full firmware build (first run downloads about 1 GB of toolchain)
pio run -t upload       # flash a connected ESP32
```

`pio device monitor` is not usable: UART0 carries the binary bridge protocol and logs travel as
`LOG` frames that the PC app prints. See [firmware/README.md](firmware/README.md).

Do not commit `.pio/` or the generated `firmware/sdkconfig.esp32dev`; change settings in
`firmware/sdkconfig.defaults` instead (delete the generated file to regenerate it).

## Before you open a pull request

- `python -m pytest pc` passes.
- If you touched `app/`: `npm run typecheck`, `npm test`, `cargo fmt --all --check`,
  `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass (from `app/`, after
  `npm run build`), and the three golden generators pass with `--check`.
- `cd firmware && pio test -e native` passes, and `pio run -e esp32dev` builds if you touched firmware
  code that is not host-tested (`bt_hid.c`, `bt_btc.c`, `link.c`, `settings.c`).
- New logic with a branch, a loop, parsing or timing has a test, in the style of the existing ones
  (pytest for `pc/`, Unity for the pure-C modules, `#[test]` and the fakes of `bridge-core::testkit` for the
  Rust crates, `*.test.ts` run by `npm test` for the front-end).
- Markdown links still resolve: `python -I tools/check_md_links.py`.
- Docs are updated: behaviour changes go in the matching README, and if you changed a number that is
  quoted in docs, fix the docs too.
- Keep the diff focused. Do not reformat files you are not changing.

CI runs the same checks on every pull request (`.github/workflows/ci.yml`).

## Protocol changes

[docs/PROTOCOL.md](docs/PROTOCOL.md) is the contract between the firmware and the PC side, and no side may
change it alone. **A pull request that changes `docs/PROTOCOL.md` must update every implementation in the same
PR**: the firmware (`firmware/src/protocol.h`, `frame_parser.c`, the handler), the app
(`app/crates/procon-protocol` and what uses it) and the Python reference (`pc/protocol.py` and what uses it),
plus tests on all sides and the regenerated goldens (`app/tools/golden`). Mention the change and its effect on
older firmware or PC app versions in the PR description and in [CHANGELOG.md](CHANGELOG.md). If a
frame length changes (as STATS did from 24 to 26 bytes), the old side should ignore it with one
clear message, not crash.

## Code style

- **Python:** follow the surrounding code: type hints, short comments that say why, no new
  dependencies without a reason. Do not rename modules. Hot-path code in the input loop stays free
  of sleeps, polling and allocations that can be avoided.
- **Rust and TypeScript (`app/`):** `cargo fmt` and clippy clean (`-D warnings`); the hot path of `bridge-core`
  (`bridge-input`, `bridge-rx`) stays free of allocation, locks shared with the UI, logging and sleeps
  (`docs/APP-DESIGN.md` section 4.3); numbers are ported as Python computes them (`round_ties_even`,
  `rem_euclid`); no Tauri types in `bridge-core`. The front-end keeps pure helpers in `src/ui/*.ts` with tests.
- **C:** match `firmware/src` (4-space indent, `-Wall` clean; the `native` tests build with `-Wextra`),
  pure logic in modules that build under `native` (`pace.c`, `pro_report.c` and friends) so it can be
  tested on the host. Code that talks to ESP-IDF stays in `bt_hid.c`, `bt_btc.c`, `link.c`,
  `settings.c`, `main.c`.
- **Docs:** plain, concrete, say what was measured and what was not. State units.
- **Commits:** short imperative subject line; [Conventional Commits](https://www.conventionalcommits.org/)
  are welcome but not required.

## Reporting hardware test results

You have an ESP32 and a Switch 2 (or a Switch 1): please run the plan in
[docs/LATENCY.md](docs/LATENCY.md) (about 30 minutes) and open a
[hardware test report](https://github.com/NoxLoveYa/esp32-procon-bridge/issues/new?template=hardware_test_report.yml).
Include:

- firmware version (printed at boot: `procon-bridge x.y.z boot`), console and its system version,
  ESP32 board, controller and how it connects (Scuf receiver in PS5 mode, DualSense, DS4);
- the settings you tried (`gap`, `mode`, `gyro`, `sniff`), the effective gap, refused total and
  link drops;
- the pasted `--latency` summary (Python bridge) or the app's Latency section > Copy summary, which has the same
  text;
- failures too: "never paired" or "dropped after 20 s" with the `[esp32]` log lines is as useful as
  a clean run. Pairing problems are the most likely early failure, so include the log lines
  `class of device 0x...` and any `acl disconnected, reason 0x..`.

Please do not post anything that identifies you (serial numbers, account details) in a report.

## Reporting bugs and asking questions

Use the [bug report](https://github.com/NoxLoveYa/esp32-procon-bridge/issues/new?template=bug_report.yml)
form. For security issues see [SECURITY.md](SECURITY.md).
