# Releasing the Procon Bridge app

How a release of the desktop app ([`app/`](../app/README.md)) is built and published, what it holds, and what
is still unrecorded. Back to the [project README](../README.md). The design behind it is
[APP-DESIGN.md](APP-DESIGN.md) section 2.4 and work package WP9.

> Status: the releases so far are [`v0.4.0`](https://github.com/NoxLoveYa/esp32-procon-bridge/releases/tag/v0.4.0)
> (published 2026-12-01 17:55 UTC) and [`v0.5.0`](https://github.com/NoxLoveYa/esp32-procon-bridge/releases/tag/v0.5.0)
> (published 2026-12-01 23:37 UTC, the latest). CI built their drafts on 2026-12-01. The record at the end of this file holds only what a build and a run showed; nothing in it is filled
> in from memory.

## What a release holds

A tag `vX.Y.Z` starts [`.github/workflows/release.yml`](../.github/workflows/release.yml). It builds the firmware
on Ubuntu, then the app on `windows-latest`, and creates a **draft** GitHub release with these files. Nothing is
published until you do it by hand.

| File | What it is |
|---|---|
| `Procon-Bridge_<version>_x64-setup.exe` | NSIS installer, per user (`installMode: currentUser`), no administrator rights |
| `Procon-Bridge-<version>-portable.zip` | `procon-bridge.exe`, `LICENSE`, `README.txt` (made by `app/scripts/portable.ps1`) |
| `Procon-Bridge-firmware-<version>.zip` | The firmware bundle embedded in the exe, for "Flash from file": `manifest.json` (schema 2) and one folder of images per board (`esp32-devkit/bootloader.bin`, `partitions.bin`, `firmware.bin`) |
| `SHA256SUMS.txt` | SHA-256 of the three files above |

The exe carries the firmware it was built with (`app/src-tauri/build.rs` embeds the staged bundle), so the
installer and the portable zip need nothing else. The firmware in a release is the firmware of the tagged commit,
built by the same workflow.

## Staging the firmware bundle

The app embeds a firmware bundle from `app/src-tauri/firmware/` (not tracked by git). It is made by the `stage`
example of the `firmware-flash` crate, which replaced `app/scripts/stage-firmware.ps1`:

```
firmware-<board>/                one folder per board (the CI artifacts; `firmware/out/<board>` of images.sh is the same)
  bootloader.bin  partitions.bin  firmware.bin  build.json
        │  cargo run -p firmware-flash --example stage -- --from <artifacts> --to src-tauri/firmware
        ▼
src-tauri/firmware/
  manifest.json                  schema 2: impl, version, git, protocol, one entry per board
  esp32-devkit/bootloader.bin  partitions.bin  firmware.bin
```

- `build.json` is written by `firmware/scripts/images.sh` (run by the job `firmware-rs-build` in `ci.yml` and the job
  `firmware` in `release.yml`): `board`, `version` (the version of `firmware/Cargo.toml`), `git`, `impl` (`rust`),
  `protocol`, and the file sizes. The CI artifact of a board is `firmware-<board>` (and `firmware-<board>-debug-log`,
  never bundled). Up to 0.3.0 the firmware was C and `impl` was `c` (artifact `firmware-esp32-devkit-c`).
- `stage` checks every build against the layout of its board (`boards/<id>/`, crate `procon-boards`: bootloader,
  partition table and app offsets, partition sizes, the protected `nvs` and `phy_init`), refuses a mix of versions or
  of implementations (`--impl rust|c` picks one, `rust` by default), skips debug builds, writes the bundle and
  verifies it.
- `--check` verifies an existing bundle and writes nothing: `cargo run -p firmware-flash --example stage -- --to
  src-tauri/firmware --check` prints `bundle ok: 1 board`.
- The manifest never chooses an offset. The app checks every segment against the board's layout when it reads the
  manifest, and a segment that reaches a protected partition is rejected. A manifest of schema 1 (single board, the
  0.2.0 and 0.3.0 releases) is still read: it is board `esp32-devkit` with an unknown implementation.
- `src-tauri/build.rs` reads the manifest (schema 2 only) and embeds one `include_bytes!` per listed file. No
  manifest, or an old one, means no bundled firmware: the app offers "Flash from file" only.

## Cut a release

1. **Pick the version** and write it everywhere. It lives in `app/package.json`, `app/package-lock.json`,
   `app/src-tauri/tauri.conf.json`, `app/Cargo.toml` (`[workspace.package]`) and the workspace crates' entries in
   `app/Cargo.lock`, plus the firmware's: `firmware/Cargo.toml` and, in `firmware/Cargo.lock`, `procon-firmware` and
   the app crates it uses by path. One script keeps them equal:

   ```powershell
   cd app
   node scripts/version.mjs set X.Y.Z
   node scripts/version.mjs check
   ```

   The CI job `app-version` runs `check` on every push and pull request.
2. **Changelog.** Move the finished entries of `## [Unreleased]` in [CHANGELOG.md](../CHANGELOG.md) under a new
   `## [X.Y.Z] - <date>` heading and add its link reference at the bottom.
3. **Green CI.** Open a pull request or push to `main` and wait for every job of
   [`ci.yml`](../.github/workflows/ci.yml): `app-windows` builds the same installer and portable zip a release
   does and uploads them as the artifact `procon-bridge-windows`.
4. **Build and try it on the dev PC** (optional but recommended, see "Local release build" below). Run the
   installer, check the tray icon, the pairing and the checklist of
   [APP-DESIGN.md](APP-DESIGN.md) section 12.3 that applies to what changed, and fill in the record at the end of
   this file.
5. **Tag and push** (a person does this; the workflow never creates a tag):

   ```powershell
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

   The first step of the Windows job fails when the tag and the version in the files differ
   (`node scripts/version.mjs check --tag vX.Y.Z`). A tag with a hyphen (`vX.Y.Z-rc.1`) makes a pre-release; the
   version in the files must then be `X.Y.Z-rc.1` too.
6. **Publish.** Open the draft release, replace the placeholder notes with the changelog entry, check the files
   and `SHA256SUMS.txt`, and publish. Delete the draft and the tag if something is wrong; a published
   tag is not moved.

## Local release build

The same steps as the `app-windows` job, from `app/`:

```powershell
# after building the firmware (firmware/README.md; on Windows with a short CARGO_TARGET_DIR, then
# `bash scripts/images.sh --target-dir <that dir> -- --locked` in firmware/, which writes firmware\out\esp32-devkit):
cargo run -p firmware-flash --example stage -- --from ..\firmware\out
npm ci
npm run tauri build         # target\release\procon-bridge.exe, target\release\bundle\nsis\Procon Bridge_<version>_x64-setup.exe
npm run portable            # target\release\bundle\portable\Procon-Bridge-<version>-portable.zip
```

Without staged firmware the build still works, but the exe cannot flash the bundled firmware (Cargo prints a
warning for release builds), so do not ship it. `npm run portable` stops with a message when the exe is missing.
A local build is not byte-for-byte the CI build; only the CI build is released.

## CI jobs

| Job | Runs on | What it runs |
|---|---|---|
| `lint` | Ubuntu | `ruff check tools --select E9,F` (syntax errors and unused or undefined names only) on `tools/` |
| `docs-links` | Ubuntu | `python -I tools/check_md_links.py`: every relative link and `#anchor` in every `.md` file resolves |
| `boards` | Ubuntu | validates `boards/` (`procon-boards check`), prints the build matrix of the boards CI builds, clippy and tests of `procon-boards` |
| `app-version` | Ubuntu | `node scripts/version.mjs check`: one version in all places (the app's five files and the firmware's manifest and lock) |
| `app-rust` | Ubuntu, Windows | `cargo fmt --all --check`, clippy with `-D warnings` and `cargo test` for `procon-protocol`, `procon-fw-core`, `bridge-core`, `firmware-flash` (all with `--locked`), a `no_std` build of `procon-protocol` and `procon-fw-core` for `thumbv7em-none-eabihf` (Ubuntu), then the release-mode `imu_drift` and `no_alloc` tests. The `golden_frozen` tests of the three crates fail when a golden fixture is edited; `c_frozen` and `unity_map_complete` of `procon-fw-core` need no C compiler |
| `app-frontend` | Ubuntu | `npm ci`, `typecheck`, `test`, `build` |
| `firmware-rs-build` | Ubuntu, needs `boards` | the firmware, one run per board: the `unsafe` check, build, clippy, fmt, `images.sh` (the frozen `partitions.bin` hash, the image header, the size limits, the bootloader's IDF version), the debug-log build and images, the build-script checks, then prunes stale IDF builds before the cache is saved. Artifacts `firmware-<board>` and `firmware-<board>-debug-log`. About 30 minutes cold, a few warm. (The name is from when the Rust firmware lived in `firmware-rs/`.) |
| `app-windows` | Windows, needs `firmware-rs-build` | stage the firmware artifacts with the `stage` example and check the bundle (`manifest.json` must say `impl: rust`; see "Staging the firmware bundle"), `npm ci`, `npm run build`, clippy and `cargo test` for the whole workspace, the headless timing smoke (allowed to fail), `npm run tauri build`, `npm run portable`, uploads the artifact `procon-bridge-windows` |

`src-tauri` is only compiled on Windows: it needs the built `dist/` and the Windows SDK. The Linux leg of
`app-rust` therefore covers the pure crates, and is also the first run of `bridge-core`'s Linux link and the
golden tests off Windows. If a Linux-only failure shows up, it is a platform difference (for example the libm
behind the tilt constants and the rumble bits) to be understood, not a test to relax.

## Unsigned installer

The installer, the portable exe and the zip are **not code signed**. What users see:

- **SmartScreen.** Windows shows "Windows protected your PC" when a user runs an unsigned file downloaded from the
  internet. It stops warning only when the file or a signing certificate has built up reputation, which takes time
  and many downloads. Users click **More info**, then **Run anyway**. The same applies to the unzipped portable exe.
- **No UAC prompt.** The installer is per user and needs no administrator rights, so Windows has no "Unknown
  publisher" elevation prompt to show. SmartScreen still names the publisher as unknown.
- **Antivirus.** An unsigned program that raises its own priority class, opens HID and COM devices and flashes a
  chip can be flagged or sent for cloud analysis. A false positive is possible; reporting it to the vendor usually
  clears it. Say so in the release notes when it happens.
- **WebView2.** The installer downloads the WebView2 bootstrapper when it is missing (Tauri's default). The
  portable zip does not: its `README.txt` states the requirement.

Signing needs a certificate: an OV certificate removes "Unknown publisher" but builds SmartScreen reputation
slowly; an EV certificate normally gives immediate reputation at a higher price and stricter identity checks;
Azure Trusted Signing is cheaper and has identity and region rules. Prices and availability are **to be checked**
before deciding. Signing would happen after the build (Tauri's `signCommand` for Windows, or `signtool`); the
installer's behaviour does not change.

## Things to know

- The app identifier `dev.proconbridge.app` names the settings folder (`%APPDATA%`) and the WebView2 data
  (`%LOCALAPPDATA%`). It must not change after the first release, or users lose their settings.
- The installer, a portable copy and a `tauri dev` run share the identifier, so they share settings, and only one
  of them should hold the controller and the COM port at a time. Release builds allow one running instance.
- The firmware version shown in the app is the one in the bundled `manifest.json`
  (the `version` of `firmware/Cargo.toml`, through `build.json`). It follows the app version: `version.mjs` writes
  and checks it with the rest, so a release always carries a firmware that says which release it is from.
- Dependabot opens weekly pull requests for Cargo and npm (`/app`), pip and the Actions used here. `espflash` is
  pinned (`=4.7.0`) on purpose and ignored by it.

## Record of builds and tests

For each release record: the commit, the tag, the files with size and
SHA-256, what was run (CI run link, local build, installer on a clean user account), and what was **not** run. The
hardware checklist of [APP-DESIGN.md](APP-DESIGN.md) section 12.3 and the latency comparison with the Python bridge
(work package WP10) are recorded in this file and in [LATENCY.md](LATENCY.md).

### v0.4.0, published 2026-12-01 17:55 UTC (built by CI as a draft)

- Commits: `f24bf63` `chore(release): 0.4.0`, then `96ce991` `fix(release): update firmware lock for 0.4.0` (the
  firmware lock now names the path crates at 0.4.0; `ci.yml` run 46698660283 failed on `--locked` before it).
- Tag: `v0.4.0`, annotated (tag object `97b9514`), on `96ce991`.
- CI on `96ce991`: [run 46699761136](https://github.com/NoxLoveYa/esp32-procon-bridge/actions/runs/46699761136),
  all 9 jobs passed.
- Release: [run 46702052600](https://github.com/NoxLoveYa/esp32-procon-bridge/actions/runs/46702052600), all 4 jobs
  passed (`boards (validate, matrix)`, `firmware build (esp32-devkit)`, `app build (windows)`, `draft GitHub release`).
- Release: [v0.4.0](https://github.com/NoxLoveYa/esp32-procon-bridge/releases/tag/v0.4.0), published 2026-12-01
  17:55 UTC (it was a draft when built). Files, with the SHA-256 the release reports:

  | File | Bytes | SHA-256 |
  |---|---|---|
  | `Procon-Bridge_0.4.0_x64-setup.exe` | 3835861 | `065d4efa3bcf5b017c6a5c776dab9bc51bf1a4e2308f1d05be9fcef5c2f112c9` |
  | `Procon-Bridge-0.4.0-portable.zip` | 5107348 | `a49e3623d63f528aefced07e9acc6f2acce821e22ab29c1f369a9e1c8fcc8bd2` |
  | `Procon-Bridge-firmware-0.4.0.zip` | 541940 | `e0ccb5e4accc1d1930f2fb314b0128d2d2e202839b5fa3bc1b676d7345a47788` |
  | `SHA256SUMS.txt` | 298 | `7fb6731aebb9f37c7e81ad793e4829514cb3a5457cbdbab83fa77eb7ab6eb9e2` |

- Firmware manifest (checked after download): schema 2, `impl` `rust`, `version` `0.4.0`, `git` `96ce991`, protocol 2,
  board `esp32-devkit` (4MB): `bootloader.bin` at 4096 (18320 bytes), `partitions.bin` at 32768 (3072 bytes),
  `firmware.bin` at 65536 (821104 bytes).
- Not run: the installer on a clean user account, the release exe on the hardware. Published by hand after the
  build (step 6 above).

### v0.5.0, published 2026-12-01 23:37 UTC (built by CI as a draft)

- Commits: `d10b34d` `feat(app): show the gyro on the live controller` (the last of the five commits pushed to `main`
  after `3fc7a63`, pushed as `3fc7a63..d10b34d`), then `a33b622` `chore(release): 0.5.0` (the version in all places,
  `CHANGELOG.md`, and `firmware/Cargo.lock` with the three path crates at 0.5.0, nothing else changed in it).
- Rebuilt: the first draft (tag on `a33b622`, release run 46765368442) had a firmware manifest that still said
  `0.4.0`, because `firmware/Cargo.toml` was not bumped although the firmware had changed (standby). Fixed by
  `cb5b5d3` `fix(release): firmware version 0.5.0`: `firmware/Cargo.toml` and `firmware/Cargo.lock` are now written and
  checked by `version.mjs` with the app version. The unpublished draft and the tag were deleted, and the tag was
  made again on `cb5b5d3`. The numbers below are those of the rebuild.
- Tag: `v0.5.0`, annotated (tag object `8dd1e4e`), on `cb5b5d3`.
- CI on `d10b34d`: [run 46759889551](https://github.com/NoxLoveYa/esp32-procon-bridge/actions/runs/46759889551), all
  jobs passed. CI on `cb5b5d3`: [run 46768482528](https://github.com/NoxLoveYa/esp32-procon-bridge/actions/runs/46768482528),
  all 9 jobs passed.
- Release: [run 46770457201](https://github.com/NoxLoveYa/esp32-procon-bridge/actions/runs/46770457201), all 4 jobs
  passed (`boards (validate, matrix)`, `firmware build (esp32-devkit)`, `app build (windows)`, `draft GitHub release`).
- Release: [v0.5.0](https://github.com/NoxLoveYa/esp32-procon-bridge/releases/tag/v0.5.0), published 2026-12-01
  23:37 UTC, the latest (it was a draft when built). Files, with the SHA-256 the release reports (the firmware zip checked against the downloaded file):

  | File | Bytes | SHA-256 |
  |---|---|---|
  | `Procon-Bridge_0.5.0_x64-setup.exe` | 3852242 | `5a6516a07ef56005a379c049a758041e4811ffb65cac09d17edd3dffafcdff48` |
  | `Procon-Bridge-0.5.0-portable.zip` | 5123709 | `5697336dfd3d9bf0a994f7608d991d0e102fc02048e9f0c0873f0e0b627e66a3` |
  | `Procon-Bridge-firmware-0.5.0.zip` | 543865 | `4bb3e5569710b60fcb56353e200fcb1ed8f9586aa1fbc20c14c48b1b52ab0065` |
  | `SHA256SUMS.txt` | 298 | `7eaeab8f2801b57013e8ab3d4e1630bc7bfec48e6b32daf7f4ff77ed7cc1b17a` |

- Firmware manifest (checked after download): schema 2, `impl` `rust`, `version` `0.5.0`, `git` `cb5b5d3`, protocol 2,
  board `esp32-devkit` (4MB): `bootloader.bin` at 4096 (18320 bytes), `partitions.bin` at 32768 (3072 bytes, SHA-256
  `a11982a2...ee98a`, the frozen one), `firmware.bin` at 65536 (824976 bytes, SHA-256 `7b5e752c...b7de`).
- Not run: the installer on a clean user account, the release exe on the hardware. Published by hand after the
  build (step 6 above).

### v0.5.1, built by CI as a draft (not yet published)

- Commits: `02c35e8` `fix(firmware): stay connected while Bluetooth audio plays (power saving auto)`, then `f5fddd5`
  `chore(release): 0.5.1` (the version in all 16 places, `CHANGELOG.md`: `## [0.5.1] - 2026-12-02` above an empty
  `## [Unreleased]`, and its link references).
- Tag: `v0.5.1`, annotated (tag object `bad39f0`), on `f5fddd5`.
- CI on `f5fddd5`: [run 46950232475](https://github.com/NoxLoveYa/esp32-procon-bridge/actions/runs/46950232475), all 9
  jobs passed.
- Release: [run 46953139109](https://github.com/NoxLoveYa/esp32-procon-bridge/actions/runs/46953139109), all 4 jobs
  passed (`boards (validate, matrix)`, `firmware build (esp32-devkit)`, `app build (windows)`, `draft GitHub release`).
- Release: v0.5.1, a draft (`isDraft` true) at
  [untagged-e1df47c9fa5b3923adfe](https://github.com/NoxLoveYa/esp32-procon-bridge/releases/tag/untagged-e1df47c9fa5b3923adfe).
  It is not published; publishing is a separate, manual step (step 6 above). Files, with the SHA-256 the release
  reports (the firmware zip and `SHA256SUMS.txt` checked against the downloaded files):

  | File | Bytes | SHA-256 |
  |---|---|---|
  | `Procon-Bridge_0.5.1_x64-setup.exe` | 3851333 | `7811224edd8a647cba084b2ea4f253fb169d69932981f2994f35d922e0d742b5` |
  | `Procon-Bridge-0.5.1-portable.zip` | 5124642 | `d903975af64575a0d66ce16320070ed8d6bc25034a09102c03b46a6990a782d0` |
  | `Procon-Bridge-firmware-0.5.1.zip` | 545101 | `915098334671d66a3c7bf60c43cc87b7b83338eff32fa279ac53035cd7bb71bc` |
  | `SHA256SUMS.txt` | 298 | `ca6a1b3dcbd35dbe2d04837ac5d7dff78bbc848b465e58b67899247e59ee0902` |

- Firmware manifest (checked after download): schema 2, `impl` `rust`, `version` `0.5.1`, `git` `f5fddd5`, protocol 2,
  board `esp32-devkit` (4MB): `bootloader.bin` at 4096 (18320 bytes, SHA-256 `977d227a...2b247`),
  `partitions.bin` at 32768 (3072 bytes, SHA-256 `a11982a2...ee98a`, the frozen one), `firmware.bin` at 65536
  (827248 bytes, SHA-256 `a4dd2791...03b7`).
- Checks before the push, all passed: `version.mjs check --tag v0.5.1`, `npm ci`, `typecheck`, `test`;
  `cargo fmt --all --check`, `clippy --locked --workspace --all-targets -D warnings`, `cargo test --locked --workspace`;
  the firmware `cargo build --locked --release`; `tools/check_md_links.py` (159 links, 0 broken); `actionlint`.
- Not run: the installer on a clean user account, the release exe on the hardware. Not tested on the radio before
  release (user's choice): the BTA power-manager quiet step and the sniff pacing.

### Hardware run on the dev PC, 2026-12-01 (local build, not a release)

What ran: `target\release\procon-bridge.exe` of app 0.3.0 built locally with `npm run tauri build -- --no-bundle`
(no installer, no portable zip), firmware 0.2.0 (`b79ef42-dirty`, the working tree) staged into it
(`firmware.bin` SHA-256 `5746ec78...bc288`), an ESP32-WROOM-32 (CP210x) on COM3 bonded to a Switch 2, the Scuf
Omega receiver `1B1C:3A29` in PS5 mode. The Switch 2 was on and had been in a game. The pad was left alone for
almost all of the run (nobody pressed a button on purpose; its sticks and IMU were at rest). Driven only through
the WebView2 debug port and `__TAURI_INTERNALS__` (no input to the desktop).

| WP10 step | Result | Evidence |
|---|---|---|
| Firmware build | pass | the PlatformIO build of the C firmware (0.2.0 then) succeeded; staged; `npm run tauri build` finished |
| Flash with the flash crate (`flash_cli`) | pass | a variant build (default gap 7) was written for real: 3 segments erased, written, verified at 460800 baud, `done`; the NVS range `0x9000..0xf000` was listed as kept; the boot LOG then read `procon-bridge 0.2.0 boot, reset reason 1`, `settings: gap=7 ...`, `reconnect to stored host 48:F1:EB:24:BE:F7`, and the ESP32 was streaming (state 4, player LED 1) 3 s after the reset. Flashing the build that was already on the chip skipped all three segments ("unchanged, skipped") and ended `done` |
| Flash with the app's `flash_firmware` (bundled image) | pass | `{source:"bundled", erase_nvs:false}` resolved ok; progress events `connecting`, `writing` (to 604720 of 604720 bytes), `verifying`, `resetting`, `done` ("Firmware 0.2.0 written"); the app reopened the port by itself, the ESP32 reconnected to the Switch (states 2, 3, 4, LED 1) and `streaming 0x30: min gap 6 ms` followed; the pairing survived |
| Headless against the ESP32 | pass | reconnect then streaming, 125 reports/s, 0 refused, sniff 0.0 ms; numbers in [LATENCY.md](LATENCY.md#app-vs-python-measured-dev-pc-2026-12-01) |
| Python vs headless, 30 s each | pass | PC avg 0.018 ms against 0.058 ms, RTT 1.16 against 1.17 ms, est 2.79 against 3.04 to 3.08 ms (acceptance: PC avg not above Python, RTT not above Python + 0.05 ms) |
| `--priority tc` against the MMCSS default | no difference | PC avg 0.018 ms in both, TIME_CRITICAL max/p99 slightly higher; default left on MMCSS |
| Release exe: auto-detect, start, stream | pass | window shown, Scuf and COM3 found, `streaming` with player LED 1 at the first `get_state`, 6 s after the launch (the log: serial opened, the ESP32 answered 0.5 s later) |
| 60 s of `get_state` / `latency` / `live` events | pass | `live` 30.0 per second, `latency` 1.0 per second, 125 accepted, 0 refused, 0 bad writes. One 60 s window had a Switch-side link drop in it (see below) |
| Stop, Start | pass | Stop: `running false`, phase `stopped`, COM3 free (the next program opened it); Start: streaming 0.44 s later |
| `request_status` | pass | STATUS state 4 / LED 1 answered |
| `set_settings` gap 8, then unset; `reset_esp_config` | pass | `cfg 0x01=8` reply `applied`, STATS `gap 8 (eff 8)`; unset sent `cfg 0xFF reset`, gap back to 6; `reset_esp_config` after `gap=8, sniff=0` ended on `cfg 0xFF reset: gap=6 mode=1 gyro=2 sniff=0`, the stored `esp` map empty |
| Hidden window (close to tray) | pass | the log says `window: hidden or minimized`; `latency` kept coming at 1 per second (30 in 30 s), `live` stopped (0), PING stopped (RTT and est empty) as designed; with "keep measuring in the background" on, RTT 1.18 ms and est 2.77 ms came back while hidden; ESP32 STATS 250 inputs and 125 accepted a second throughout |
| 8 ms keep-alive while hidden | not tested | the Omega reports 250 times a second even when idle, so the keep-alive never fires on this pad (`keepalives` stayed 0). Proving it needs the pad to stop reporting (switched off), which nobody could do in this run. `NtQueryTimerResolution` read 1 ms with the bridge running, stopped and hidden, but another program on the PC holds 1 ms too, so that proves nothing about the app |
| Second launch | pass | the second process exited at once, the first showed its window (`window: visible`), `live` back at 30 per second |
| 4 minute run in the app | pass | 240 of 240 seconds at 125 accepted, 0 refused, 0 bad writes, PC avg 0.019 ms (max 0.28 ms), RTT avg 1.17 ms, est avg 2.85 ms, sniff 0 |

Checklist items of section 12.3 that this run covers: 2 (controller card data: `1B1C:3A29`, dualsense, USB, nominal
scales, no rumble, from `get_state`; not the screen), 4 (port found and STATUS read; the version only after a boot, see
below), 6 (partly: bundled flash works and the pairing survives; "no bridge firmware" banner and "Erase pairing and
settings" not run on purpose), 10 (partly: gap, reset through `cfg` replies; not layout swap on the Switch, not a
restart of the app or the ESP32), 11 (the latency panel against `headless`: same numbers, from the events, not from
the screen), 14 (close hides, streaming continues; tray Stop/Start/Quit not clicked), 16, 17 (the Python bridge ran on the
same hardware after the app was stopped, port free). Not run: 1, 3, 5, 7, 8 (a fresh pairing), 9 (nobody
moved the pad), 12 (hot-plug), 13 (sleep/resume), 15 (the Run entry; the first start of the release exe wrote it
because of `autostart_defaulted`, and it was removed again with `set_autostart(false)`), 18 (30 minutes: only 4).

Findings, none fixed because none blocks the app:

- **A Switch link drop once during a run** (`acl disconnected, reason 0x113`, remote user terminated), 32 s after the
  first streaming that followed the app's flash. The firmware reconnected by itself in 1.6 s (states 2, 3, 4), the app
  kept streaming and showed state 2 then 3 then 4. It did not happen in any of the 11 Python and headless runs of 30 s
  or in the 4 minute run.
- **The firmware version is not shown after a flash from the app.** The app reopens the port after the ESP32 has
  rebooted, so it misses the boot LOG; `firmware_info.device` stays `null` until the next boot while the app has
  the port (an EN tap). The boot LOG was read with the scripted INPUT tool (`procon_input --reset`, then a Python script) instead.
- **The Python bridge's `--latency --latency-seconds 30` run ended in an access violation** (`0xC0000005`) after the
  30th per-second line in 3 of 6 runs, before printing the summary (the other runs, one of them with
  `-X faulthandler`, printed it and exited 0). Not investigated; it was the reference implementation (removed in
  0.4), not the app.
- Hot-plug (item 12) and the keep-alive with a silent pad (item 15) need a person and were not run.
