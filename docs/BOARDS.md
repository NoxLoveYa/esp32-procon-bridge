# Boards: how to add one

A **board** is a data file, `boards/<id>/board.toml`, plus the partition table next to it. The app reads the
board list to find your ESP32, to pick the firmware image and to flash it at the right offsets. CI checks every
board file. Adding a board for a chip the project already supports needs no app code.

Back to the [project README](../README.md). Related: [V2-DESIGN.md](V2-DESIGN.md) (design, section 5),
[PROTOCOL.md](PROTOCOL.md) (the serial link a board carries), [ARCHITECTURE.md](ARCHITECTURE.md),
[CONTRIBUTING.md](../CONTRIBUTING.md).

- [1. What a board is](#1-what-a-board-is)
- [2. Requirements: Bluetooth Classic](#2-requirements-bluetooth-classic)
- [3. Add a board on a supported chip family](#3-add-a-board-on-a-supported-chip-family)
- [4. Field reference](#4-field-reference)
- [5. Add a chip family](#5-add-a-chip-family)
- [6. What CI checks](#6-what-ci-checks)
- [7. The template](#7-the-template)

## 1. What a board is

- A **chip family** is a chip with its Bluetooth stack and its way of being flashed. Today there is one:
  `esp32` (Espressif's Bluedroid, flashed with `espflash`).
- A **board** is one product, or a class of identical products, built on a family. Its file names the chip, the
  flash layout, the USB-UART chips you find on it, the link pins and a few notes.
- One firmware image per board. Two boards can share the same image.
- The files live in [`boards/`](../boards): [`esp32-devkit`](../boards/esp32-devkit/board.toml) is the first
  board and [`_template`](../boards/_template/board.toml) is the commented starting point.

The app (board detection arrives with the V2 work packages of the design) finds a board in this order: your choice in the app (override), then the board id the firmware reports
over the serial link (frame `INFO`), then a chip probe with `espflash`, then the only board whose USB-UART chip
matches the port. A flash always checks the connected chip against the board first and refuses on a mismatch:
there is no "force" button, because an image for another chip cannot work.

## 2. Requirements: Bluetooth Classic

The Switch talks to a Pro Controller over **Bluetooth Classic (BR/EDR) HID**. The bridge makes the ESP32 look
like a Pro Controller, so the chip needs a Classic radio. Bluetooth Low Energy (BLE) cannot do this: the Switch
does not pair BLE gamepads as controllers.

Only the original ESP32 has Bluetooth Classic. Every other Espressif family is BLE only or has no Bluetooth,
so **those boards cannot work and CI rejects a board file that names them**:

| `chip.family` | Bluetooth | Result |
|---|---|---|
| `esp32` | Classic + BLE | **Supported** (ESP32-WROOM-32, WROVER, PICO-D4 and the like) |
| `esp32s2` | none | Rejected: "ESP32-S2 has no Bluetooth. A Switch Pro Controller needs Bluetooth Classic: use a classic ESP32 board (ESP32-WROOM-32)." |
| `esp32s3`, `esp32c2`, `esp32c3`, `esp32c5`, `esp32c6`, `esp32c61`, `esp32h2` | BLE only | Rejected: "`<Chip>` has Bluetooth LE only, not Bluetooth Classic, which a Switch Pro Controller needs. Use a classic ESP32 board (ESP32-WROOM-32)." (`<Chip>` is the chip's name, for example ESP32-S3) |
| `esp32p4` | no radio | Rejected: "ESP32-P4 has no radio." |
| anything else | | Rejected: not a known chip family |

Two more refusals come from the chip the app finds on the port, not from a board file:

- A **single-core ESP32** (ESP32-SOLO): "This is a single-core ESP32 (ESP32-SOLO). The firmware runs its tasks on
  the second core and does not support it yet." A board file must say `cores = 2`.
- An ESP32 with **Bluetooth disabled in its eFuses**: "This ESP32 has Bluetooth disabled in its eFuses."

So an ESP32-S3, ESP32-C3 or ESP32-C6 dev board is not a candidate, however popular. If you only have one of those,
buy a classic ESP32 board (an ESP32-WROOM-32 DevKit costs a few euros).

### A possible future family: Raspberry Pi Pico W and Pico 2 W

The Pico W and Pico 2 W (RP2040 / RP2350 with the CYW43 radio) have Bluetooth Classic. The only BR/EDR HID
device stack for them is BTstack, which is C. A port is possible and would be a new chip family (section 5): a
firmware crate that implements the same hardware traits on embassy-rp, a `uf2` flash method in the app (copy
the image to the `RPI-RP2` drive), and capability entries for `rp2040` and `rp2350`. **None of that exists
yet.** Until it does, a board file with `family = "rp2040"` fails the check with a sentence that says so, and a
`flash.method = "uf2"` fails too.

## 3. Add a board on a supported chip family

This is for another ESP32 board: the same chip, another module, USB-UART chip, pins or flash size.

1. **Copy the template.** `boards/_template/` becomes `boards/<id>/`. The id is 3 to 32 characters of `a-z`,
   `0-9` and `-`, for example `esp32-wrover-kit`. The folder name and the `id` key must be equal.
2. **Fill in `board.toml`.** Every value in the template has a comment. Change `status` to `experimental`
   while the board is untested, and `firmware.build` to `true` when CI should build it. Leave out optional keys
   you do not know (`[pins]`, `aliases`): a wrong pin is worse than none.
3. **Add `partitions.csv`.** Copy the one from `boards/esp32-devkit/` unless your flash is different. Never move
   `nvs` or `phy_init`: the pairing with the Switch lives in `nvs`, and a normal flash never writes it.
4. **Validate.** From the repository root:

   ```
   cd app
   cargo run --locked -p procon-boards --example boards -- check ../boards
   ```

   The output is `ok: 2 boards (esp32-devkit, <id>), 1 template`. Any other output is a list of problems,
   one sentence each, with the rule that failed. Fix them and run it again.
5. **Build the firmware** for the board. The Rust firmware takes the board from an environment variable:

   ```
   cd firmware-rs
   PROCON_BOARD=<id> cargo build --release
   ```

   The build fails when the board is unknown, when `firmware.crate` is not the crate that builds, or when
   `firmware.features` differ from the cargo features that are on. (`firmware-rs/` and its README arrive with the
   Rust firmware, work package WP9 of the [design](V2-DESIGN.md); until then steps 1 to 4 are fully checked and
   the C firmware builds the `esp32-devkit` board only.)
6. **Flash and test on the board.** In the app, use *Flash from file*, then run the short hardware checklist
   below and attach the results to your pull request with the
   [hardware test report](../.github/ISSUE_TEMPLATE/hardware_test_report.yml) form.

The short checklist (numbers from the parity checklist in [V2-DESIGN.md](V2-DESIGN.md), section 3.12.4):

| ID | Check | Pass |
|---|---|---|
| H01 | Boot | The app shows the board id, the version and the firmware implementation (frame `INFO`); the boot LOG lines and the neutral rumble are there |
| H03 | Discoverability | After *Pair*, the ESP32 is found as `Pro Controller` with class of device `0x002508` (`python tools/bt_inquiry.py --find "Pro Controller"` exits 0) |
| H04 | Fresh pairing | On the Switch's *Change Grip/Order* screen the controller pairs, `auth ok` is logged, the state reaches 4 (streaming) and a button press arrives |
| H06 | Streaming, 5 minutes | About 125 accepted reports per second, no refused sends, effective gap 6 ms |
| H19 | UART health | 5 minutes at 250 Hz with no `link: dropped` lines after boot |

A board with `status = "supported"` needs all five to pass on real hardware, with the board named in the report.

## 4. Field reference

`board.toml`, schema 1. Unknown keys are rejected. Integers may be written in hex (`0x1000`).

### Top level

| Key | Type | Rules | Example |
|---|---|---|---|
| `schema` | integer | Required. Must be `1` | `1` |
| `id` | string | Required. 3 to 32 of `a-z`, `0-9`, `-`. Equal to the folder name. Ids are unique. A leading `_` is only for `_template` | `"esp32-devkit"` |
| `name` | string | Required. Not empty. Shown in the app | `"ESP32 DevKit (ESP32-WROOM-32)"` |
| `status` | string | Required. `supported` (built, offered, hardware tested), `experimental` (built, offered, not fully tested) or `planned` (checked only, never built or offered) | `"supported"` |
| `aliases` | array of strings | Optional. Other names people know the board by | `["DOIT ESP32 DevKit V1"]` |
| `maintainers` | array of strings | Optional. GitHub handles of people who can test it | `["@NoxLoveYa"]` |

### `[chip]`

| Key | Type | Rules | Example |
|---|---|---|---|
| `family` | string | Required. The `espflash` chip name, in lowercase. Must be a family with Bluetooth Classic: only `esp32` (section 2) | `"esp32"` |
| `cores` | integer | Required. For `esp32` it must be `2` (the firmware runs tasks on core 1) | `2` |
| `min_revision` | string | Required. `"major.minor"` of the oldest chip revision you tested. Information only | `"1.0"` |
| `bt_classic` | boolean | Required. Must be `true`: CI rejects `false` | `true` |

### `[flash]`

| Key | Type | Rules | Example |
|---|---|---|---|
| `method` | string | Required. `espflash` is the only method the app implements | `"espflash"` |
| `min_size` | string | Required. The smallest flash the board ships with: `256KB`, `512KB`, `1MB`, `2MB`, `4MB`, `8MB`, `16MB`, `32MB`, `64MB` or `128MB`. At least the end of the last partition | `"4MB"` |
| `mode` | string | Required. `qio`, `qout`, `dio` or `dout`. Written in the image header | `"dio"` |
| `freq` | string | Required. `20MHz`, `26MHz`, `40MHz` or `80MHz`. Written in the image header | `"40MHz"` |
| `baud` | integer | Required. Serial speed while flashing, 115200 to 2000000 | `460800` |
| `bootloader_offset` | integer | Required. Where the bootloader goes. For `esp32` it must be `0x1000` | `0x1000` |
| `partition_table_offset` | integer | Required. After the bootloader, a multiple of `0x1000` | `0x8000` |
| `partitions` | string | Required. The partition table CSV: a file name inside the board folder, no path | `"partitions.csv"` |
| `app_partition` | string | Required. The partition the application image goes to. It must exist, be of type `app` and start at a multiple of `0x10000` | `"factory"` |
| `protect` | array of strings | Required. Partitions a normal flash never writes. Each must exist and none may be the app. It must list the `nvs` partition | `["nvs", "phy_init"]` |

The partitions in `partitions.csv` must not overlap each other, the bootloader (`bootloader_offset` up to
`partition_table_offset`) or the partition table (one sector at `partition_table_offset`). Every row needs an
explicit offset and size, and there must be an `nvs` partition (type `data`, subtype `nvs`). Allowed type names
are `app` and `data`; numbers may be hex, decimal or use the `K` and `M` suffixes.

### `[usb]`

These are hints: the same USB-UART chips are on many boards.

| Key | Type | Rules | Example |
|---|---|---|---|
| `bridges` | array of tables | Required (may be empty). Each has `vid`, `pid` (non-zero integers) and `name` (not empty). A VID:PID pair appears once per board | `{ vid = 0x10C4, pid = 0xEA60, name = "CP210x" }` |
| `reset` | string | Optional. `dtr-rts`: the default `espflash` reset sequence works. The only value for now | `"dtr-rts"` |

### `[link]`

The serial link of [PROTOCOL.md](PROTOCOL.md): the UART the USB-UART chip is wired to.

| Key | Type | Rules | Example |
|---|---|---|---|
| `uart` | integer | Required. 0, 1 or 2 | `0` |
| `tx_pin` | integer | Required. A GPIO of the chip that can output: for `esp32` 0 to 39 but not 34 to 39 (input only) and not 6 to 11 (SPI flash). Differs from `rx_pin` | `1` |
| `rx_pin` | integer | Required. A GPIO of the chip, not 6 to 11 | `3` |
| `baud` | integer | Required. The link speed, 9600 to 5000000 | `921600` |

### `[firmware]`

| Key | Type | Rules | Example |
|---|---|---|---|
| `crate` | string | Required. The platform crate that builds this board. Only `procon-firmware` exists | `"procon-firmware"` |
| `features` | array of strings | Required (may be empty). Cargo features of that crate for this board. Each must exist in the crate's `Cargo.toml` and appear once | `[]` |
| `build` | boolean | Required. `true`: CI builds the board (also needs `status` other than `planned`) | `true` |

### `[pins]` (optional)

| Key | Type | Rules | Example |
|---|---|---|---|
| `status_led` | table | Optional. `gpio` (an output pin, not 6 to 11, not a link pin) and `active_high` (boolean). Leave it out until it is verified on the board | `{ gpio = 2, active_high = true }` |
| `boot_button` | integer | Optional. A GPIO of the chip | `0` |

### `[notes]` (optional)

| Key | Type | Rules | Example |
|---|---|---|---|
| `text` | string | Optional. Free text for people: what the board is, what you tested, anything odd | `"Tested: Elegoo ESP32 (CP2102)."` |

## 5. Add a chip family

A new family (another chip with Bluetooth Classic, such as the Pico W) is code, not just a file. The design
([V2-DESIGN.md](V2-DESIGN.md), section 5.8) draws the boundary so that the project logic does not change:

1. **Firmware logic.** `procon-fw-core` holds every firmware rule (pacing, report building, the connection
   state machine) as `no_std` code that never touches a chip. A family implements its hardware traits: `Clock`,
   `HostLink` (the UART), `Store` (settings and the pairing address), `HidDevice` (the Bluetooth Classic HID
   device role of that stack), `StackQuirks` (stack-specific repairs; may be empty) and `System`, plus its own
   tasks and timer.
2. **A platform crate** that does this, for example `firmware-rp` for the Pico. It is the `firmware.crate` of the
   board files of that family. Add its name to `KNOWN_FIRMWARE_CRATES` in `procon-boards`.
3. **A capability entry** in `procon-boards/src/chips.rs`: the chip's name, its radio, the cores the firmware
   supports, the bootloader offset and the GPIO rules. Without Bluetooth Classic the entry cannot be accepted.
4. **A flash method** in the app's `firmware-flash` crate if the family is not flashed with `espflash` (the Pico
   copies a `.uf2` file to a drive), and the name in `KNOWN_FLASH_METHODS`.
5. **A CI job** that builds the new crate for each of its boards (the `matrix` command lists the boards to build).
6. **Hardware tests**: the parity checklist of the design on the real board.

Open an issue before you start: this is weeks of work, not a pull request.

## 6. What CI checks

The `boards` job of [`ci.yml`](../.github/workflows/ci.yml) runs
`cargo run --locked -p procon-boards --example boards -- check ../boards`, then `... -- matrix ../boards` (the
list of boards to build, as JSON for a workflow matrix), and the unit tests of the crate. `check` applies these
rules to every board and to the template. Each failure is one sentence that names the board, the rule and the fix.

| # | Rule |
|---|---|
| 1 | `id` is `[a-z0-9-]{3,32}` and equals the folder name; ids are unique |
| 2 | `schema` is 1, every required field is there, no unknown field |
| 3 | `chip.family` is a known family with Bluetooth Classic, and `chip.bt_classic` is `true` (and `cores` is right) |
| 4 | `flash.method` is implemented by the app; `flash.min_size` holds the last partition; the bootloader offset is the chip's |
| 5 | `partitions.csv` parses; `app_partition` and every `protect` entry exist; `nvs` exists and is protected; nothing overlaps the bootloader, the table or another partition |
| 6 | USB VID and PID are non-zero and not repeated |
| 7 | The link pins are valid GPIOs of the family (for the ESP32: 0 to 39, TX not 34 to 39, none of 6 to 11) |
| 8 | `firmware.crate` is known and every feature exists in that crate's `Cargo.toml` |
| 9 | `pins.status_led.gpio` is an output, not a flash pin and not a link pin |
| 10 | While the C firmware exists, `boards/esp32-devkit/partitions.csv` is the same file as `firmware/partitions.csv` |

The test suite also checks that the `esp32-devkit` table builds a `partitions.bin` with the SHA-256 of the one
the shipped C firmware writes, so the flash layout cannot drift unnoticed.

## 7. The template

[`boards/_template/board.toml`](../boards/_template/board.toml) is a complete board file with a comment on every
key. Its `status` is `planned`, so CI validates its shape without building or offering it. It has no
`partitions.csv`: copy that file from `esp32-devkit` when you copy the template. The id `_template` and a folder
name starting with `_` are reserved for it, and the check fails if the template is removed.
