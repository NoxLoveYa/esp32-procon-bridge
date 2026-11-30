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
| Linux kernel `drivers/hid/hid-nintendo.c` and `drivers/hid/hid-playstation.c` | GPL-2.0 | Axis conventions, IMU resolutions and calibration formulas (facts and constants); no code |
| [SDL](https://github.com/libsdl-org/SDL) `SDL_hidapi_switch.c`, `SDL_hidapi_ps4.c`, `SDL_hidapi_ps5.c` | zlib | Axis conversion between the Pro Controller and PlayStation pads, report layouts, IMU sample order; no code |

Repository URLs and licenses were checked against the GitHub API on 2026-11-30.

## Dependencies

Not vendored. Installed at build or run time.

| Dependency | License | Used by |
|---|---|---|
| [ESP-IDF](https://github.com/espressif/esp-idf) 5.5 (via PlatformIO `espressif32@6.13.0`) | Apache-2.0 | Firmware framework, including the Bluedroid Bluetooth stack |
| [PlatformIO](https://platformio.org/) | Apache-2.0 | Firmware build and test tool |
| [Unity](https://github.com/ThrowTheSwitch/Unity) | MIT | Firmware host unit tests (fetched by PlatformIO) |
| [hidapi](https://pypi.org/project/hidapi/) (Python package) | BSD-3-Clause, GPL-3.0 or the HIDAPI license (dual) | PC app: HID access |
| [pyserial](https://pypi.org/project/pyserial/) | BSD-3-Clause | PC app: serial port |
| [pytest](https://pytest.org/) | MIT | PC app tests |

All of these are compatible with using them from a GPL-3.0 project.

## Trademarks

Nintendo, Nintendo Switch, Switch 2 and Pro Controller are trademarks of Nintendo. PlayStation,
DualSense and DualShock are trademarks of Sony Interactive Entertainment. SCUF and Omega are
trademarks of their owners. This project is not affiliated with or endorsed by any of them.
