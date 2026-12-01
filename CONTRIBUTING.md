# Contributing

Thanks for helping. This project is **experimental**: the code is unit tested on a host but has not
been verified on a real Switch 2. The most valuable contribution right now is a **hardware test
report**, then fixes that come out of one.

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md). Contributions are
licensed under the [GPL-3.0](LICENSE), like the rest of the project.

## Layout

```
app/        Procon Bridge desktop app (Tauri 2, Rust crates + React front-end), tests next to the code
firmware/   ESP-IDF firmware in C (PlatformIO), host tests in firmware/test. The shipped firmware
firmware-rs/ The experimental Rust firmware (ESP-IDF, esp toolchain); its logic is app/crates/procon-fw-core.
            Not shipped: the C firmware stays the release until the hardware parity run passes
boards/     One board.toml per supported board (docs/BOARDS.md)
docs/       PROTOCOL.md (serial contract), LATENCY.md (hardware test plan), ARCHITECTURE.md,
            APP-DESIGN.md (app design), CONTROLLERS.md (controllers, button map, gyro, rumble),
            BOARDS.md (boards, how to add one), RELEASE.md (how a release is built)
tools/      Small Python scripts (Bluetooth inquiry check, markdown link check; standard library only).
            The scripted INPUT source is a Rust example: app/crates/bridge-core/examples/procon_input.rs
```

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) first: it says where to change what. To add a board see
[docs/BOARDS.md](docs/BOARDS.md), to support another controller see [docs/CONTROLLERS.md](docs/CONTROLLERS.md), and
for the experimental Rust firmware see [firmware-rs/README.md](firmware-rs/README.md).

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
Embedding the firmware in a local build is optional: `cargo run -p firmware-flash --example stage -- --pio ..\firmware\.pio\build\esp32dev` (from `app/`).

**Frozen fixtures.** The JSON files under `app/crates/*/tests/golden/` were generated from the Python reference
bridge (commit `8950b84`), which no longer exists, so they are the only record of a second implementation. They are
frozen: `tests/golden_frozen.rs` in `procon-protocol` and `bridge-core` pins each one by SHA-256 and fails if one
changes. Never edit or regenerate a fixture and never relax a Rust test to make it pass. When behaviour changes on
purpose, add a **new** fixture whose expected values you worked out by hand from the documented rule, replay it in a
test and pin it in `golden_frozen.rs`. See the `tests/golden/README.md` of each crate.

The app version is in five files; change it only with `node scripts/version.mjs set <version>` (see
[docs/RELEASE.md](docs/RELEASE.md)).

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

- If you touched `app/`: `npm run typecheck`, `npm test`, `cargo fmt --all --check`,
  `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass (from `app/`, after
  `npm run build`), and no golden fixture is edited (`golden_frozen` passes).
- `cd firmware && pio test -e native` passes, and `pio run -e esp32dev` builds if you touched firmware
  code that is not host-tested (`bt_hid.c`, `bt_btc.c`, `link.c`, `settings.c`).
- New logic with a branch, a loop, parsing or timing has a test, in the style of the existing ones
  (Unity for the pure-C modules, `#[test]` and the fakes of `bridge-core::testkit` for the Rust crates,
  `*.test.ts` run by `npm test` for the front-end).
- Markdown links still resolve: `python -I tools/check_md_links.py`.
- Docs are updated: behaviour changes go in the matching README, and if you changed a number that is
  quoted in docs, fix the docs too.
- Keep the diff focused. Do not reformat files you are not changing.

CI runs the same checks on every pull request (`.github/workflows/ci.yml`).

## Protocol changes

[docs/PROTOCOL.md](docs/PROTOCOL.md) is the contract between the firmware and the PC side, and no side may
change it alone. **A pull request that changes `docs/PROTOCOL.md` must update every implementation in the same
PR**: the firmware (`firmware/src/protocol.h`, `frame_parser.c`, the handler) and the app
(`app/crates/procon-protocol` and what uses it), plus tests on both sides. The frozen golden fixtures stay as
they are; a changed frame gets a new fixture. Mention the change and its effect on
older firmware or PC app versions in the PR description and in [CHANGELOG.md](CHANGELOG.md). If a
frame length changes (as STATS did from 24 to 26 bytes), the old side should ignore it with one
clear message, not crash.

## Code style

- **Python (`tools/`):** standard library only; follow the surrounding code: type hints, short comments that say why.
- **Rust and TypeScript (`app/`):** `cargo fmt` and clippy clean (`-D warnings`); the hot path of `bridge-core`
  (`bridge-input`, `bridge-rx`) stays free of allocation, locks shared with the UI, logging and sleeps
  (`docs/APP-DESIGN.md` section 4.3); the numbers the golden fixtures pin keep their rounding (`round_ties_even`,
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
- the pasted summary: the app's Latency section > Copy summary, or the end of `headless --seconds N`;
- failures too: "never paired" or "dropped after 20 s" with the `[esp32]` log lines is as useful as
  a clean run. Pairing problems are the most likely early failure, so include the log lines
  `class of device 0x...` and any `acl disconnected, reason 0x..`.

Please do not post anything that identifies you (serial numbers, account details) in a report.

## Reporting bugs and asking questions

Use the [bug report](https://github.com/NoxLoveYa/esp32-procon-bridge/issues/new?template=bug_report.yml)
form. For security issues see [SECURITY.md](SECURITY.md).
