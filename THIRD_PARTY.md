# Third-party references and dependencies

esp32-procon-bridge is licensed under the [GPL-3.0](LICENSE).

**No third-party source code was copied into this project.** It was written from protocol knowledge.
Byte tables that are facts of the Nintendo Switch Pro Controller protocol (the HID report descriptor,
SPI flash stick and IMU parameters, rumble tables) match the references below because they are
dictated by the console, not because they were copied. The projects below were read as references only.
If you believe something here is attributed wrongly, please open an issue.

## Reference material

| Source | License | Used for |
|---|---|---|
| [dekuNukem/Nintendo_Switch_Reverse_Engineering](https://github.com/dekuNukem/Nintendo_Switch_Reverse_Engineering) (`bluetooth_hid_notes.md`, `bluetooth_hid_subcommands_notes.md`, `spi_flash_notes.md`, `imu_sensor_notes.md`, `rumble_data_table.md`) | none stated in the repository (documentation only; used as a reference for facts, nothing copied) | Report, subcommand, SPI flash, IMU and rumble formats |
| [Brikwerk/nxbt](https://github.com/Brikwerk/nxbt) | MIT | SDP record and descriptor bytes, subcommand replies, pairing pitfalls, Switch 2 notes |
| [cajunpanda/bluetooth-nes-advantage](https://github.com/cajunpanda/bluetooth-nes-advantage) `docs/switch_pro_protocol.md` | MIT | Switch 2 Class of Device requirement, handshake order, sniff behaviour, Switch 2 wedge note |
| [NathanReeves/BlueCubeMod](https://github.com/NathanReeves/BlueCubeMod) | Apache-2.0 | ESP32 Bluedroid flow (device name, CoD 0x002508, MAC via base MAC, reply layout) |
| [HandHeldLegend/HOJA-ESP32-Baseband](https://github.com/HandHeldLegend/HOJA-ESP32-Baseband) | none stated in the repository (read only for behaviour: 170-byte descriptor with a 9-byte output 0x10, 8 ms cadence, base MAC minus 2) | Cross-check |
| [mart1nro/joycontrol](https://github.com/mart1nro/joycontrol) (original of mzyy94's fork) | GPL-3.0 | Concepts only; no code taken |
| [decryptu/pokeldn](https://github.com/decryptu/pokeldn) `hardware_pad` page | AGPL-3.0 | Read only for measured Bluedroid behaviour (15 ms congestion, back-off times); no code |
| [wozt/pcble2gamepad](https://github.com/wozt/pcble2gamepad) | GPL-3.0 | Read only for the Switch 2 validation status; no code |
| [pedjaaaaa/Scuf-Omega-PS5-for-PC](https://github.com/pedjaaaaa/Scuf-Omega-PS5-for-PC) | MIT | Facts only: the SCUF receiver in PS mode puts the touch block one byte early; no code |
| Linux kernel `drivers/hid/hid-nintendo.c` and `drivers/hid/hid-playstation.c` | GPL-2.0 | Axis conventions, IMU resolutions and calibration formulas, and the touchpad report layout of `hid-playstation.c` (facts and constants); no code |
| [SDL](https://github.com/libsdl-org/SDL) `SDL_hidapi_switch.c`, `SDL_hidapi_ps4.c`, `SDL_hidapi_ps5.c` | zlib | Axis conversion between the Pro Controller and PlayStation pads, report layouts, IMU sample order; no code |

Repository URLs and licenses were checked against the GitHub API on 2026-11-30.

## Dependencies

Not vendored. Installed at build or run time.

| Dependency | License | Used by |
|---|---|---|
| [ESP-IDF](https://github.com/espressif/esp-idf) 5.5 (via PlatformIO `espressif32@6.13.0`) | Apache-2.0 | Firmware framework, including the Bluedroid Bluetooth stack |
| [PlatformIO](https://platformio.org/) | Apache-2.0 | Firmware build and test tool |
| [Unity](https://github.com/ThrowTheSwitch/Unity) | MIT | Firmware host unit tests (fetched by PlatformIO) |

All of these are compatible with using them from a GPL-3.0 project. The scripts in `tools/` use the Python
standard library only.

The firmware, in C and in Rust, links Espressif's closed-source Bluetooth controller library
(`libbtdm_app.a`, part of the ESP-IDF distribution and licensed by Espressif for use on its chips). It is not
vendored here: the build fetches it with ESP-IDF.

### Rust firmware (`firmware-rs/`)

Not vendored: the build fetches them, and `firmware-rs/Cargo.lock` pins the crates. Versions are the ones of
`docs/V2-DESIGN.md` section 3.5; licenses are the ones the packages declare (read on 2026-12-01). The firmware's
own license is GPL-3.0-only. The lock file holds 152 packages for the firmware and its build script, 4 of them this
project's own crates; the others are MIT, Apache-2.0, Zlib, ISC, BSD-3-Clause or Unlicense, mostly as
"MIT OR Apache-2.0".

| Dependency | License | Used by |
|---|---|---|
| [ESP-IDF](https://github.com/espressif/esp-idf) v5.5.3 (cloned by esp-idf-sys; the same release as the C firmware's PlatformIO build) | Apache-2.0 | Firmware framework, including the Bluedroid Bluetooth stack that `components/procon_bt_shim` is compiled against |
| [esp-idf-sys](https://github.com/esp-rs/esp-idf-sys) 0.39.0, [esp-idf-hal](https://github.com/esp-rs/esp-idf-hal) 0.48.0, [esp-idf-svc](https://github.com/esp-rs/esp-idf-svc) 0.54.2 | MIT OR Apache-2.0 | Raw IDF bindings and the IDF build, UART and threads, NVS |
| [embuild](https://github.com/esp-rs/embuild) 0.33.7 | MIT OR Apache-2.0 | `build.rs`: links the IDF build |
| [ldproxy](https://github.com/esp-rs/embuild) 0.3.5 | MIT OR Apache-2.0 | Linker proxy of the esp-idf-sys builds |
| [espup](https://github.com/esp-rs/espup) 0.19.0 and the esp Rust toolchain 1.100.0.0 ([esp-rs/rust-build](https://github.com/esp-rs/rust-build)) | MIT OR Apache-2.0 (espup); Rust and its LLVM fork under their own licenses (MIT OR Apache-2.0, Apache-2.0 with LLVM exceptions) | Xtensa `rustc` and its installer: build tools, not linked into the image |
| Xtensa GCC `xtensa-esp-elf` 14.2.0 (installed by esp-idf-sys) | GPL-3.0-or-later with the GCC runtime library exception | Cross compiler of the IDF's C code: a build tool |
| [critical-section](https://crates.io/crates/critical-section) 1.2 (implemented in `firmware-rs/src/platform/espidf/critical.rs`) | MIT OR Apache-2.0 | Critical sections |

### Desktop app (`app/`)

Not vendored: Cargo and npm fetch them at build time, and the exact versions are pinned in `app/Cargo.lock` and
`app/package-lock.json`. Licenses are the ones the crates and packages declare in their metadata (read on
2026-12-01). The app's own license is GPL-3.0-only.

Rust, direct dependencies (the lock file holds 490 third-party crates in total):

| Dependency | License | Used by |
|---|---|---|
| [tauri](https://github.com/tauri-apps/tauri) 2, `tauri-build`, `tauri-plugin-autostart`, `tauri-plugin-single-instance` | Apache-2.0 OR MIT | Application shell, tray, autostart, single instance |
| [hidapi](https://crates.io/crates/hidapi) 2.6.7 (builds the bundled C library [libusb/hidapi](https://github.com/libusb/hidapi), BSD-3-Clause, GPL-3.0 or the HIDAPI license) | MIT | `bridge-core`: HID access |
| [serialport](https://crates.io/crates/serialport) 4.10.1 | MPL-2.0 | `bridge-core`, `firmware-flash`: port enumeration, Linux link, espflash's port type |
| [espflash](https://github.com/esp-rs/espflash) 4.7.0 (as a library) | MIT OR Apache-2.0 | `firmware-flash`: flashing the ESP32 |
| [windows](https://github.com/microsoft/windows-rs) 0.62 | MIT OR Apache-2.0 | Overlapped COM port, timers, priorities, hot-plug, file dialog |
| [rtrb](https://crates.io/crates/rtrb), [crossbeam-channel](https://crates.io/crates/crossbeam-channel) | MIT OR Apache-2.0 | Wait-free rings, command channel |
| [triple_buffer](https://crates.io/crates/triple_buffer) 9 | MPL-2.0 | Latest controller state to the supervisor |
| serde, serde_json, thiserror, sha2 | MIT OR Apache-2.0 | Types, settings file, errors, image checksums |
| [toml](https://crates.io/crates/toml) 1.2 | MIT OR Apache-2.0 | `procon-boards`: the board files (`boards/<id>/board.toml`) |
| [critical-section](https://crates.io/crates/critical-section) 1.2 | MIT OR Apache-2.0 | `procon-fw-core`: the critical sections of the bridge state |
| tracing, tracing-subscriber, tracing-appender | MIT | Logging |
| proptest (tests only) | MIT OR Apache-2.0 | Decoder robustness tests |
| [cc](https://crates.io/crates/cc) (optional, dev only: the `c-parity` tests of `procon-fw-core`) | MIT OR Apache-2.0 | Compiles the C firmware's pure modules for the differential tests |

npm, direct dependencies:

| Dependency | License | Used by |
|---|---|---|
| [react](https://react.dev/), react-dom 19 | MIT | Front-end |
| [zustand](https://github.com/pmndrs/zustand) 5 | MIT | Front-end state |
| [@tauri-apps/api](https://github.com/tauri-apps/tauri) 2 | Apache-2.0 OR MIT | Front-end to shell calls |
| @tauri-apps/cli 2 (build) | Apache-2.0 OR MIT | `tauri build`, `tauri dev` |
| [vite](https://vite.dev/) 7, @vitejs/plugin-react, [esbuild](https://esbuild.github.io/) (tests), @types/* | MIT | Build and tests |
| [typescript](https://www.typescriptlang.org/) 5 | Apache-2.0 | Type check |

The transitive Rust crates are MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0 or dual licenses of those; seven
are MPL-2.0, a file-level copyleft that allows use from a GPL-3.0 program. A crate offering "MIT OR
Apache-2.0 OR LGPL-2.1-or-later" or "MIT OR GPL-3.0-only" is used under its permissive option. At run time the app
uses Microsoft's WebView2 runtime (not bundled; the installer downloads it when missing). The installer is made
with [NSIS](https://nsis.sourceforge.io/) (zlib/libpng-style license), which Tauri downloads at build time. All of
this is compatible with using it from a GPL-3.0 project; the build can be audited with `cargo metadata` and
`npm ls --all`.

## Trademarks

Nintendo, Nintendo Switch, Switch 2 and Pro Controller are trademarks of Nintendo. PlayStation,
DualSense and DualShock are trademarks of Sony Interactive Entertainment. SCUF and Omega are
trademarks of their owners. This project is not affiliated with or endorsed by any of them.
