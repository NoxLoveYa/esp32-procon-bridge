# Contributing

Thanks for helping. This project is **experimental**: the code is unit tested on a host but has not
been verified on a real Switch 2. The most valuable contribution right now is a **hardware test
report**, then fixes that come out of one.

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md). Contributions are
licensed under the [GPL-3.0](LICENSE), like the rest of the project.

## Layout

```
pc/         Python 3.12 bridge app (HID -> serial), tests in pc/tests
firmware/   ESP-IDF firmware (PlatformIO), host tests in firmware/test
docs/       PROTOCOL.md (serial contract), LATENCY.md (hardware test plan), ARCHITECTURE.md
```

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) first: it says where to change what.

## Dev setup

### PC app (`pc/`)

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
- `cd firmware && pio test -e native` passes, and `pio run -e esp32dev` builds if you touched firmware
  code that is not host-tested (`bt_hid.c`, `bt_btc.c`, `link.c`, `settings.c`).
- New logic with a branch, a loop, parsing or timing has a test, in the style of the existing ones
  (pytest for `pc/`, Unity for the pure-C modules).
- Docs are updated: behaviour changes go in the matching README, and if you changed a number that is
  quoted in docs, fix the docs too.
- Keep the diff focused. Do not reformat files you are not changing.

CI runs the same checks on every pull request (`.github/workflows/ci.yml`).

## Protocol changes

[docs/PROTOCOL.md](docs/PROTOCOL.md) is the contract between the two halves and neither side may
change it alone. **A pull request that changes `docs/PROTOCOL.md` must update both halves in the same
PR**: `pc/protocol.py` (and what uses it) and the firmware (`firmware/src/protocol.h`,
`frame_parser.c`, the handler), plus tests on both sides. Mention the change and its effect on
older firmware or PC app versions in the PR description and in [CHANGELOG.md](CHANGELOG.md). If a
frame length changes (as STATS did from 24 to 26 bytes), the old side should ignore it with one
clear message, not crash.

## Code style

- **Python:** follow the surrounding code: type hints, short comments that say why, no new
  dependencies without a reason. Do not rename modules. Hot-path code in the input loop stays free
  of sleeps, polling and allocations that can be avoided.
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
- the pasted `--latency` summary;
- failures too: "never paired" or "dropped after 20 s" with the `[esp32]` log lines is as useful as
  a clean run. Pairing problems are the most likely early failure, so include the log lines
  `class of device 0x...` and any `acl disconnected, reason 0x..`.

Please do not post anything that identifies you (serial numbers, account details) in a report.

## Reporting bugs and asking questions

Use the [bug report](https://github.com/NoxLoveYa/esp32-procon-bridge/issues/new?template=bug_report.yml)
form. For security issues see [SECURITY.md](SECURITY.md).
