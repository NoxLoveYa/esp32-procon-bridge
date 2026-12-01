# Hardware parity: C baseline (WP15) and Rust results (WP16)

Part of [esp32-procon-bridge](../README.md). The checklist is [`V2-DESIGN.md`](V2-DESIGN.md) section 3.12.4 (H01 to
H24); what to watch per item is [`../firmware-rs/HW-PARITY-INPUTS.md`](../firmware-rs/HW-PARITY-INPUTS.md). This
file holds the **C firmware 0.3.0 baseline** (measured on real hardware, WP15) and an empty **Rust column** that WP16
fills. WP16 compares the Rust firmware against the numbers below, never against the design's round figures.

Verdict: `Parity: PASS (2 accepted deviations, H24 after merge)`

The two accepted deviations are in section 12.2; the user session (H03, H04, H11, H12, H13, H14, touchpad in a game) is in
section 12.1.

## 1. Session

| What | Value |
|---|---|
| Date | 2026-12-01 |
| Repo | main at `d7ca66d` (clean tree, nothing committed by WP15 except the files named in section 9) |
| Board | Elegoo ESP32-WROOM-32 (CP210x on COM3), ESP32 rev v3.1, 4 MB flash, 40 MHz crystal, MAC `28:05:a5:e2:d6:5c` |
| Console | Nintendo Switch 2 `48:F1:EB:24:BE:F7`, on its charger, home screen, bonded to the ESP32 before and after the session |
| Controller | SCUF Omega receiver `1B1C:3A29`, PS5 mode, DualSense USB layout, 250 Hz, nobody touching it during the streaming runs |
| PC side | `headless` (bridge-core release example, the app's bridge without a window, MMCSS priority) and `procon_input`, built from main with `CARGO_TARGET_DIR=C:\t\hw\tgt`. The Procon Bridge app was stopped |
| Firmware before | C 0.2.0 (older than V2, no INFO), gap 6, sniff 0, same bond |
| Firmware under test | C 0.3.0 from main (`pio run -e esp32dev`, staged with the `stage` example, flashed with `flash_cli --board auto`, no NVS erase) |
| Release image | `firmware.bin` 584000 bytes, sha256 `9836fa635ac1e7ac6713618f0bd00a796d8e3bba816c41c39cf287ed9368c20b`, bootloader `ed520a83...`, partitions `a11982a2...` |
| Debug image | `pio run -e esp32debug`: `firmware.bin` 750288 bytes, sha256 `1ac8420462002930caf0007f40386f15f0a8c2dc95187cb1ca2f3d99442cb758`; INFO build flags `0x01`, capabilities `0x0003` (debug commands). Used for H05 (0x77 half), H09, H10, H20, then the release image was flashed back |
| Final state of the board | C 0.3.0 release image, bonded, reconnects by itself, defaults gap 6 / mode 1 / gyro 2 / sniff 0 (see section 8) |

Rollback insurance taken **before** any write (read-only `espflash read-flash`, 460800 baud):

| File | What | Size | sha256 |
|---|---|---|---|
| `C:\t\hw\nvs-backup-c.bin` | NVS `0x9000..0xF000` | 24576 | `A16887C514D031CAB9964B82D28BDFE52A9CB571B1EBDA717AC9C6B5F6DCBD34` |
| `C:\t\hw\flash-c-full.bin` | the whole 4 MB flash (the old C 0.2.0, `b79ef42-dirty`) | 4194304 | `33D8D99279320362795B926977BE2419D8758504A86CAA3996A459764F3C9364` |

(Not committed. The full read failed in one go: a 4 MB `read-flash` times out after about 20 s on this CP210x at
460800 baud, so it was read in 256 KB pieces and one piece in 64 KB pieces; the NVS slice of the joined file equals the
separate NVS backup byte for byte.) Restore with `espflash write-bin --port COM3 0x0 flash-c-full.bin` (or the NVS
slice alone at `0x9000`).

The PC-side scripts (`fw.py` raw frame helper, `summ.py`, `touch_check.py`) and every raw log named below are in
`C:\t\hw` on the test PC and are **not** committed.

## 2. Verdict table

"C 0.3.0" is the measured baseline; "Rust 0.4.0 (WP16)" is the WP16 result on the same board, same bond, same Switch. `needs user` = cannot run without the user (it
needs a pairing, a sleep, a button on the console or a game); section 7 says exactly what the user does.

| ID | Item | C 0.3.0 baseline | State | Rust 0.4.0 (WP16) |
|---|---|---|---|---|
| H01 | Boot | INFO frame and boot LOG as in section 3; STATUS 2 at 0.9 s, 4 at 4.0 to 4.9 s after reset | measured | INFO Rust 0.4.0, esp32-devkit, rev 301, BD `7C:BB:8A:13:D7:21`, tag `d7ca66d-dirty` (length 45, flags 0x02 = dirty; debug 0x03/caps 0x0003). Boot LOG order and text equal to 3.2, `bt: sleep_disable 0x106`, neutral RUMBLE first. STATUS 2 at 0.98 to 1.02 s, 4 at 3.9 to 4.8 s. Fixed in WP16: two extra `hci 0x0C1A status 0x00:` lines at boot. Cosmetic: `cod 0x001F00 -> 0x002508` or `0x000508` (C always `0x000508`). **pass** |
| H02 | NVS survives | Flash without erase kept the bond: STATUS 2, 3, 4 in 3.9 to 4.9 s, `bd addr 7C:BB:8A:13:D7:21`; `gap=8` set, rebooted: `settings: gap=8 ...`, STATS gap 8 | measured | C to Rust flash without erase: no pairing, same `bd addr`, same bond; `gap=8` set on Rust, rebooted: `settings: gap=8 mode=1 gyro=2 sniff=0`, STATS `... 08 00 01 00 02 00 00 00 08 00`. **pass** |
| H03 | Discoverability | C live (orchestrator, after Pair): `class of device 0x002508 (want 0x002508)`, `btm: disc 2 inq 18/2048 conn 1 page 18/2048 cod 0x002508`, `hci 0x0C19 status 0x00: 03`, `hci 0x0C38 ...: 01`, `hci 0x0C39 ...: 01 33 8B 9E`, `hci 0x0C23 ...: 08 25 00` (logs `pair-c.txt`, `pair2-c.txt`) | C measured | Rust, after Pair (user session, `pair-rust.txt`): the same six lines as C: `class of device 0x002508 (want 0x002508)`, `btm: disc 2 inq 18/2048 conn 1 page 18/2048 cod 0x002508`, `hci 0x0C19 ...: 03`, `0x0C38 ...: 01`, `0x0C39 ...: 01 33 8B 9E`, `0x0C23 ...: 08 25 00`. **pass** |
| H04 | Fresh pairing | C: the Switch paired from Change Grip/Order with no L+R (once even without opening the screen: it still knew the address); STATUS 4 about 6 s after Pair | C measured | The Switch paired, the handshake ran, streaming with LED 0x01; "Pro Controller" showed on Change Grip/Order by itself, no L+R needed. **pass** |
| H05 | Re-auth race | 5 of 5 ESP32 resets and 5 of 5 debug `0x77` reach STATUS 4; no `reason 0x113`, no `connect failed` | measured | Reset x5 (final image): STATUS 4 at 4.80, 4.75, 4.73, 3.96, 4.53 s (earlier build 4.50, 4.21, 4.17, 4.80, 3.92); debug `0x77` x5: STATUS 4 at +3.71, 3.85, 3.70, 3.26, 3.71 s, always `reason 0x116`, never `0x113`; one `connect failed (status 3)` in run 4 (+1.1 s, connected on the next try; C had none). 10 of 10. **pass** |
| H06 | Streaming defaults, 5 min | 125.0 accepted/s (124 to 126), refused 0, effective gap 6, sniff 0.0 ms; wait avg 0.132 ms, enqueue avg 2.108 ms | measured | 125.1/s (124 to 126), refused 0, gap 6, sniff 0.0 ms; wait avg 0.136 ms (gate 0.145), enqueue avg 1.792 ms (gate 2.32, 15 % better), est 2.53 ms against 2.84. After the spinlock fix (see section 11.2). **pass** |
| H07 | Gap sweep 4 / 6 / 8 | 4: 205/s, 3 refused, effective gap 8 at times; 6: 125/s, 0; 8: 114.3/s, 0 (same-day re-run 189.8/s with 24 refused, 125.0/s, 114.4/s) | measured | 4: 191.6/s, 0 refused; 6: 125.2/s, 0; **8: 109.0/s (107 to 111), 0 refused: below the C range 112 to 116 (-4.7 %)**. 6 passes, 4 is info, 8 **FAIL** (section 11.3) |
| H08 | Sniff | `sniff=1` after a reboot: 24 slots (15.00 ms), 64.6 accepted/s, 1.8 refused/s; `sniff=0`: active, one enforcement try | measured | `sniff=1` after a reboot: 15.0 ms, 63.9/s (56 to 72), 1.67 refused/s; `sniff=0` live on a sniffing link: one try, the same six LOG lines in the same order as C. **pass** |
| H09 | Watchdog (debug) | `0x75`: repair line 1.74 s after the command, streaming resumes, full rate after the gap decays (about 3.3 s); `0x74`: repair 1.63 s, disconnect 2.61 s, restart 8.11 s, `reset reason 3` | measured | `0x75`: repair +1.60 s, gap back to 6 ms +3.2 s, STATUS stays 4. `0x74`: repair +1.63 s, disconnect +2.61 s, `reset reason 3` +7.9 s (C 8.11), streaming again 4.4 s after the boot line (C 4.95). Same LOG lines. **pass** |
| H10 | Congested-flag fixes (debug) | `0x76` toggles OFF/on; with fixes on 5 of 5 abrupt disconnects (`0x77`) reconnect, 0 stuck | measured | `0x76` toggles `stale-flag fixes OFF` / `on`; 5 of 5 `0x77` reconnect, 0 stuck. **pass** |
| H11 | Sleep / wake | C (orchestrator): Switch 2 sleep gives `acl disconnected, reason 0x113` with no `sub 0x06` and no `Switch asked to disconnect`; `connecting`, `connect failed (status 3)` x2 then `(status 1)` repeated; paging does not wake the console; after the user wakes it the ESP32 reconnects by itself; the idle/give-up path is never taken on Switch 2 sleep (log `user-c.txt`) | C measured | Rust (`user-rust.txt`): the Switch sent `sub 0x06` (`Switch asked to disconnect`), the firmware went idle (`disconnected, Switch asleep: idle until a button is pressed`), then `acl disconnected, reason 0x116`; a Scuf button gave `connecting`, then `connect failed (status 1)` x2 (the Switch was still asleep); after the user woke the Switch with its power button it connected and streamed. The controller cannot wake a Switch 2 on either firmware. The Switch side differs (C session: `0x113`, no `sub 0x06`); both end states are correct. **pass (parity)**, known limitation: cannot wake Switch 2 |
| H12 | Forget / unplug | C (orchestrator): Settings, Disconnect Controllers gives a plain `acl disconnected, reason 0x113`, no VC unplug; the ESP32 keeps the host and keeps paging, is not discoverable, so "Pro Controller" cannot appear on Change Grip/Order until a Pair is sent (logs `pair-c.txt`) | C measured | Rust (`user-rust.txt`): Disconnect Controllers gave `acl disconnected, reason 0x113`, then `connecting` and `connect failed`: the same as C, no VC unplug, the host is kept, the firmware is not discoverable until Pair. **pass (parity)**. Known limitation: the user needs Pair from the PC. Follow-up feature (planned in the app): L1+R1 while not connected puts the ESP32 into pairing mode |
| H13 | Rumble | Needs the Switch vibration test; the Omega has no motors | not testable | N/A: the SCUF Omega has no motors. RUMBLE frame forwarding is covered by the automated logs on both firmwares |
| H14 | Gyro | Needs a game or the controller test screen | measured by the user | In game with the new app: no drift, a 90 degree turn gives about 90 degrees. **pass** |
| H15 | CONFIG | Every key exact replies, rejections, reset, persistence over reboot | measured | Every reply identical to section 4.4 (`cfg 0x01=8`, `rejected` for 0x01=0/101, 0x02=2, 0x03=3, 0x04=2, 0x7F, `cfg 0xFF reset: gap=6 mode=1 gyro=2 sniff=0`); `0x04=0` enforcement as C; `gap=8` and reset survive a reboot. **pass** |
| H16 | PING RTT, 300 s | mean 1.16 ms, p99 1.32, max 1.49 | measured | 2921 pongs: mean 1.173 ms, p99 1.40, max 1.72 (gate 1.28). **pass** |
| H17 | Long run (10 min, user limit) | 1193 s clean, then one Switch-initiated drop (`reason 0x113`) at about 1196 s; the console auto-slept (confirmed by the user), which explains the 264 s without STATS. First 600 s: 125.0/s, wait 0.129, enqueue 2.093, RTT 1.164. `stack hw` / `hot allocs` N/A for C | measured | Release 606 s: 125.1/s, 0 refused, wait 0.141, enqueue 1.793, RTT 1.174, no drop, no restart. Debug 600 s: no drop, hot allocs `+0` at all 10 reports, heap min steady, `intr cut 0`, every stack above 1 KB except **`hciT` 408 free** (debug trace formats on it). 30 min not run (limit 10 min). **pass with the `hciT` note** |
| H18 | BUSY restart | not forced | info | not forced (`hid layer stuck busy` never seen). info |
| H19 | UART health | INPUT 250/s with no dip for 300 s and 1193 s; no `link: dropped` line in about 12 min of full-LOG runs | measured indirectly (4.10) | 5 min at 250 Hz with every LOG line kept (`fw250.py`): no `link: dropped`, STATUS 4 throughout, 300 STATS, 0 bad CRC; the same run on C: identical. **pass** |
| H20 | Debug trace (debug) | `BT_*` D/I lines at boot and on every connect, stop 2.7 s after `handshake done`, resume on a drop; ring overflow only during each connect | measured | Trace stops 2.7 s after STATUS 4 at boot, 2.6 s after a reconnect, resumes on the drop; `dbg: N log lines dropped` only during the connect (9767 lines in `h05-77-2-rdbg.txt`, C 11013), none in steady state. Needed a fix (section 11.4). **pass** |
| H21 | Touchpad offsets | Block at report byte 32 (the "one byte early" layout), verified | measured (section 5) | done in WP15. **pass** |
| H22 | Board detection and flashing | `esp32-devkit` picked; INFO answered to COMMAND 0x03 with no reboot | measured (section 6) | `flash_cli --board auto` picked `esp32-devkit`, plan keeps NVS and phy_init; INFO answered to COMMAND 0x03 while streaming, no reboot. **pass** |
| H23 | Rollback | C to C (debug image back to the release image, no erase) reconnected without pairing | partly | Rust to C: `stage-c` flashed without erase, boot LOG as 3.2 (`procon-bridge 0.3.0`), reconnect with no pairing, STATUS 4 at 3.08 s. Rust again: reconnect with no pairing, STATUS 4 at 4.37 s. **pass** |
| H24 | Merged bundle smoke | After WP14 merge | WP16 later | after merge: smoke test of the merged bundle (the app flashes the bundled Rust firmware). open |

Two things in the existing documents that the C baseline contradicts, for the WP16 reader:

- `bt: sleep_disable` reads **`0x106`** on the C firmware, not `0x0` as the H01 row and `HW-PARITY-INPUTS.md` say. It is
  `ESP_ERR_NOT_SUPPORTED` from `esp_bt_sleep_disable` and is what Rust must reproduce. A Rust `0x0` would be a difference
  to look at (probably harmless), `0x106` is parity.
- The C INFO frame has **no build tag** (length 32, tag length 0). The Rust firmware may carry a git sha there; the app
  must accept both.

## 3. H01, H02, H03: boot, NVS, discoverability

### 3.1 INFO frames (C 0.3.0, board esp32-devkit)

Release image, at boot after RUMBLE and before the boot LOG, and again as the answer to `A5 5A 11 01 03 D5`
(COMMAND 0x03, sent while streaming; same bytes):

```
payload (32 bytes): 01 01 00 03 00 00 01 00 02 00 2D 01 7C BB 8A 13 D7 21 0C 65 73 70 33 32 2D 64 65 76 6B 69 74 00
layout 1, implementation C (1), version 0.3.0, build flags 0x00, capabilities 0x0001, protocol revision 2,
chip 0 (ESP32), chip revision 301 (v3.1), BD address 7C:BB:8A:13:D7:21, board "esp32-devkit", build tag "" (length 0)
```

Debug image: `01 01 00 03 00 01 03 00 02 00 2D 01 7C BB 8A 13 D7 21 0C ...`: build flags `0x01`, capabilities `0x0003`. The
`headless` run prints the same as `firmware: C 0.3.0, board esp32-devkit, ESP32 v3.1, BD address 7C:BB:8A:13:D7:21`.
The BD address of the INFO equals the `bd addr` LOG line.

### 3.2 Boot order and LOG text the Rust firmware must reproduce (release image, seconds after the EN pulse)

```
 0.29  RUMBLE 00 01 40 40 00 01 40 40
 0.29  INFO (above)
 0.29  LOG  procon-bridge 0.3.0 boot, reset reason 1
 0.29  LOG  settings: gap=6 mode=1 gyro=2 sniff=0
 0.89  LOG  bt: sleep_disable 0x106, tx power set 0x0 (levels 4..7, +9 dBm is 7)
 0.89  LOG  auth-complete hook installed
 0.89  LOG  bd addr 7C:BB:8A:13:D7:21
 0.89  LOG  link policy 0x000F: sniff allowed while the link comes up
 0.89  LOG  reconnect to stored host 48:F1:EB:24:BE:F7
 0.89  STATUS 2 (connecting), player LEDs 0x00
 1.09  LOG  cod 0x000508 -> 0x002508 (rc 0x0)            <- 200 ms after the reconnect starts: the CoD enforcer fixes the limited-discoverable bit
 ~1.9, 2.9 STATUS 2 (every second)
 3.03  STATUS 3 (handshake)        3.03  LOG connected to 48:F1:EB:24:BE:F7
 3.33  LOG  sniff pause over: reports held 250 ms (configured 250 ms)
 3.33  LOG  input: active
 3.36  RUMBLE 00 00 00 00 00 00 00 00 ; LOG sub 0x02 ; sub 0x08 ; sub 0x10 spi read 00006000 len 16 ; ...50 len 13 ; sub 0x03 ; sub 0x04 ;
       sub 0x10 spi read 00006080 len 24 / 00006098 len 18 / 00008010 len 24 / 0000603D len 25 / 00006020 len 24 ;
       RUMBLE 00 01 40 40 00 01 40 40 ; sub 0x40 ; sub 0x30 ; sub 0x48 ; sub 0x21 ; sub 0x30
 3.90  LOG  link mode: 1 sniff entries (+1), now sniff 24 slots (15.00 ms)
 3.92  STATUS 4 (streaming), LED 0x01
 3.93  LOG  handshake done, streaming 0x30: min gap 6 ms, mode 1
 3.93  LOG  link policy 0x000F: sniff allowed while the link comes up
 3.93  LOG  sniff cleared in the link policy on this link (key 0x04 = 0)
 3.95  RUMBLE 00 00 00 00 02 78 60 40 ; RUMBLE 00 01 40 40 00 01 40 40
```

STATUS 4 arrives 3.9 to 4.9 s after the reset pulse in 8 resets of the release image (3.92, 4.02, 4.22, 4.65, 4.69,
4.73, 4.73, 4.94 s). `reset reason 1` after an EN pulse (power-on class) is what C prints; a watchdog restart prints `reset reason 3`
(section 4.6). Debug image: every line is prefixed `I (<ms>) app: ` (and cut at 120 bytes), and `BT_*` trace lines
interleave.

### 3.3 Discoverability lines (H03): from the source (captured live on C later, see 4.11)

The C firmware prints these only after entering pairing, which needs COMMAND 0x01 (it erases the bond; forbidden in this
session). From `firmware/src/bt_hid.c` and `firmware/README.md` ("Pairs, then drops"), the text Rust must give 500 ms
after entering pairing:

```
pairing: discoverable as 'Pro Controller' (open Change Grip/Order on the Switch)
class of device 0x002508 (want 0x002508)
bd addr 7C:BB:8A:13:D7:21
btm: disc 2 inq W/I conn 1 page W/I cod 0x00....
hci 0x0C19 status 0x00: 03
hci 0x0C38 status 0x00: 01
hci 0x0C39 status 0x00: 01 33 8B 9E       (README of the C firmware shows an older run with 01 00 8B 9E; the LIAC list is what matters)
hci 0x0C23 status 0x00: 08 25 00
```

Format strings: `class of device 0x%06X (want 0x002508)`, `btm: disc %u inq %u/%u conn %u page %u/%u cod 0x%06X`,
`hci 0x%04X status 0x%02X: %s`. WP16 should capture the live C text on the same pairing it needs for H04 (C first, then Rust).

## 4. Measured items (C 0.3.0)

Every STATS line below is a `headless` per-second line with the PC-side columns trimmed; "rep" = reports accepted by
the Bluetooth stack in that second, "ref" = refused, "in" = INPUT frames received, "wait" = INPUT arrival to send call
(avg/max), "enqueue" = send call to the stack's send-report event (avg/max).

### 4.1 H06 and H16 and H19: 300 s at the defaults (gap 6, mode 1, gyro 2, sniff 0), real Omega at 250 Hz

Raw: `C:\t\hw\h06-c.txt`. Per-second statistics over seconds 3 to 300:

| Number | Value |
|---|---|
| accepted/s | min 124, mean **125.0**, max 126 |
| refused | **0** over the run |
| INPUT frames/s | 250.0 |
| effective gap | 6 the whole run (no `(eff N!)`) |
| sniff interval | 0.0 ms the whole run |
| wait avg | mean **0.132 ms** (per-second avg 0.070 to 0.250); wait max peak 4.52 ms |
| enqueue avg | mean **2.108 ms** (per-second avg 2.000 to 2.210); enqueue max peak 6.75 ms |
| PC processing | avg 0.018 ms, p99 0.039, max 0.261 |
| PING RTT (H16) | 2924 pongs, mean **1.16 ms**, min 0.62, p99 1.32, max 1.49 |
| est | **2.84 ms** = pc 0.018 + serial one-way 0.581 + wait 0.135 + enqueue 2.108 |
| H19 | no `link: dropped ...` line, no state other than `streaming`, no restart |

Summary as the app's Latency page prints it (headless):

```
pad reports: 74907 (249.7/s)  interval avg 4.000 ms  sd 0.031  p99 4.096  max 4.324
pc processing: avg 0.018 ms  p99 0.039  max 0.261   (hid.read returned -> serial.write returned)
serial RTT: 2924 pongs  avg 1.16 ms  min 0.62  p99 1.32  max 1.49   one-way (RTT/2) avg 0.58 ms
esp32 (300 STATS): reports/s avg 125  refused total 0  inputs/s avg 249  wait avg 0.14 max 4.52 ms  enqueue avg 2.11 max 6.75 ms  sniff 0.0 ms  cfg gap=6 mode=1 gyro=2 sniff=0
est, pad report -> handed to the Bluetooth stack: 2.84 ms = pc 0.018 + serial one-way 0.581 + esp wait 0.135 + esp enqueue 2.108
```

Three consecutive STATS lines (seconds 151 to 153):

```
[151s] | pc avg 0.017 max 0.151 ms | rtt avg 1.18 min 1.06 max 1.30 ms (1-way 0.59) | esp rep 125 ref 0 in 250/s wait 0.21/4.45 ms enqueue 2.17/5.91 ms sniff 0.0 ms cfg gap=6 mode=1 gyro=2 sniff=0 | est 2.98 ms
[152s] | pc avg 0.017 max 0.040 ms | rtt avg 1.15 min 1.05 max 1.25 ms (1-way 0.58) | esp rep 125 ref 0 in 250/s wait 0.10/4.39 ms enqueue 2.12/5.01 ms sniff 0.0 ms cfg gap=6 mode=1 gyro=2 sniff=0 | est 2.81 ms
[153s] | pc avg 0.017 max 0.096 ms | rtt avg 1.17 min 1.08 max 1.31 ms (1-way 0.59) | esp rep 125 ref 0 in 250/s wait 0.10/4.40 ms enqueue 2.13/5.61 ms sniff 0.0 ms cfg gap=6 mode=1 gyro=2 sniff=0 | est 2.84 ms
```

Reading for WP16: the **wait** average is bimodal (about 0.07 ms in most seconds, 0.1 to 0.25 ms in seconds where a
4.4 ms max shows). The "equal ±10 %" gates are therefore: wait avg ≤ 0.145 ms, enqueue avg ≤ 2.32 ms, RTT mean ≤ 1.28 ms
(or better). Compare Rust and C the same way back to back; the first two seconds after a connect are not in these numbers.

### 4.2 H07: gap sweep (60 s each, seconds 3 to 60; sniff 0, mode 1)

Raw: `h07-gap4-c.txt`, `h07-gap8-c.txt` (gap 6 is the 300 s run above).

| gap | accepted/s (min / mean / max) | refused | effective gap seen | wait avg | enqueue avg | RTT mean |
|---|---|---|---|---|---|---|
| 4 | 170 / 205.1 / 210 | 3 in 60 s (one backoff to 8) | 4, 8 | 0.313 ms | 2.530 ms (max 15.75) | 1.165 ms |
| 6 | 124 / 125.0 / 126 | 0 | 6 | 0.132 ms | 2.108 ms | 1.163 ms |
| 8 | 112 / 114.3 / 116 | 0 | 8 | 0.381 ms | 2.158 ms | 1.166 ms |

The design's "114 / 125 / ~186" matches for 8 and 6; gap 4 gave **205/s** here (and 3 refusals; the criterion says info for 4).

```
gap 4: [31s] ... esp rep 207 ref 0 in 250/s wait 0.32/4.26 ms enqueue 2.56/13.12 ms sniff 0.0 ms cfg gap=4 ...
       [32s] ... esp rep 208 ref 0 in 250/s wait 0.31/4.31 ms enqueue 2.47/9.86 ms sniff 0.0 ms cfg gap=4 ...
       [33s] ... esp rep 209 ref 0 in 250/s wait 0.32/4.31 ms enqueue 2.68/13.76 ms sniff 0.0 ms cfg gap=4 ...
gap 8: [31s] ... esp rep 114 ref 0 in 250/s wait 0.49/4.45 ms enqueue 2.17/5.00 ms sniff 0.0 ms cfg gap=8 ...
       [32s] ... esp rep 114 ref 0 in 250/s wait 0.34/4.39 ms enqueue 2.14/4.95 ms sniff 0.0 ms cfg gap=8 ...
       [33s] ... esp rep 115 ref 0 in 250/s wait 0.42/4.42 ms enqueue 2.19/5.46 ms sniff 0.0 ms cfg gap=8 ...
```

### 4.3 H08: sniff

- `sniff=1` set live on a link that is already active (`h08-sniff1-c.txt`, 60 s): the Switch does **not** go back into
  sniff by itself; the link stays active (sniff 0.0 ms, 125/s, 0 refused). Sniff comes after a reconnect.
- `sniff=1`, then an ESP32 reset (`h08-sniff1-reboot-c.txt`, seconds 10 to 40 of the streaming run): sniff interval
  **24 slots (15.00 ms)**, accepted **64.6/s** (59 to 70), refused 56 in 31 s (**1.8/s**), wait avg 0.30 ms, enqueue avg
  1.44 ms, effective gap bouncing 6, 12, 24. LOG: `link mode: 1 sniff entries (+1), now sniff 24 slots (15.00 ms)`,
  `send refused (status 1 reason 8), gap now 12 ms`, `no refusal for 400 ms, gap back to 12 ms` ... This matches the
  LATENCY.md figure (about 65/s, 2 refused/s).

```
[ 9s] st=4 rep  65 ref   1 in 250 | wait  412/4343 us enq 1476/2269 us | sniff 15.00 ms | gap 6 (eff 6) mode 1 gyro 2 allow_sniff 1
[10s] st=4 rep  59 ref   2 in 250 | wait  296/ 627 us enq 1355/2319 us | sniff 15.00 ms | gap 6 (eff 12) mode 1 gyro 2 allow_sniff 1
[11s] st=4 rep  60 ref   2 in 250 | wait  316/ 630 us enq 1297/3317 us | sniff 15.00 ms | gap 6 (eff 12) mode 1 gyro 2 allow_sniff 1
```

- `sniff=0` on a link that is in sniff (CONFIG 0x04=0 live, from the H15 run): in the same millisecond
  `cfg 0x04=0`, `link policy 0x000F: sniff allowed while the link comes up`,
  `sniff 24 slots although refused: clearing the link policy again (try 1)`,
  `sniff cleared in the link policy on this link (key 0x04 = 0)`, `pm: acl 0x81 state 0x02 interval 24, power command pending on 0x81`,
  then `sniff cleared ...` once more. **One enforcement try**, within the "2 tries" criterion.
- `sniff=0` steady (`h08-sniff0-c.txt`, 30 s): 125.0/s, 0 refused, sniff 0.0 ms:

```
[16s] ... esp rep 125 ref 0 in 250/s wait 0.17/4.40 ms enqueue 2.14/6.10 ms sniff 0.0 ms cfg gap=6 mode=1 gyro=2 sniff=0
[17s] ... esp rep 125 ref 0 in 250/s wait 0.10/4.39 ms enqueue 2.08/6.42 ms sniff 0.0 ms cfg gap=6 mode=1 gyro=2 sniff=0
[18s] ... esp rep 125 ref 0 in 250/s wait 0.17/4.40 ms enqueue 2.05/5.34 ms sniff 0.0 ms cfg gap=6 mode=1 gyro=2 sniff=0
```

### 4.4 H15: CONFIG (`cfg-c.txt`, sent while streaming)

| Sent (key=value) | Reply |
|---|---|
| 0x01=8 | `cfg 0x01=8` |
| 0x01=0, 0x01=101 | `cfg 0x01 rejected` |
| 0x01=100, 0x01=1 | `cfg 0x01=100`, `cfg 0x01=1` (range 1..100) |
| 0x02=0, 0x02=1 | `cfg 0x02=0`, `cfg 0x02=1` |
| 0x02=2 | `cfg 0x02 rejected` |
| 0x03=0, 1, 2 | `cfg 0x03=0`, `=1`, `=2` |
| 0x03=3 | `cfg 0x03 rejected` |
| 0x04=1 | `cfg 0x04=1` then `link policy 0x000F: sniff allowed while the link comes up` |
| 0x04=2 | `cfg 0x04 rejected` |
| 0x04=0 | `cfg 0x04=0`, then the enforcement lines of section 4.3 |
| 0x7F=1 (unknown key) | `cfg 0x7F rejected` |
| 0xFF=0 | `cfg 0xFF reset: gap=6 mode=1 gyro=2 sniff=0` (then `link policy 0x000F: ...`) |

Persistence: `0x01=8` then reset: boot LOG `settings: gap=8 mode=1 gyro=2 sniff=0` and the STATS frame carries gap 8,
effective gap 8 (`... 08 00 01 00 02 00 00 00 08 00`, config gap, mode, gyro, sniff, effective gap). `0x04=1` then
reset: `settings: gap=6 mode=1 gyro=2 sniff=1`. After `0xFF` and a reset: `settings: gap=6 mode=1 gyro=2 sniff=0`
(five resets in section 4.5 all printed this).

### 4.5 H05: re-auth race (10 reconnections)

- ESP32 reset x5 (release image, `h05-reset1..5-c.txt`): STATUS 4 reached **5 of 5**, first `STATUS 4` at 4.94, 4.73,
  4.69, 4.02, 4.73 s after the reset pulse; no `acl disconnected`, no `connect failed`.
- Debug `0x77` x5 (debug image, `h05-77-1..5-cdbg.txt`, command sent 8.00 s into each run): STATUS 4 again **5 of 5**,
  3.5, 3.96, 3.16, 3.77, 3.55 s after the command (STATUS 3 after 2.0 to 2.8 s). Each run shows
  `acl disconnected, reason 0x116` (our own abrupt drop, `0x100 | 0x16`; **that is the expected local reason**), never
  `reason 0x113`, never `connect failed`. After the drop the manager reconnects with `connected to 48:F1:EB:24:BE:F7`
  and `sub 0x03` ... `handshake done, streaming 0x30: min gap 6 ms, mode 1`.
- (`BTA got event 0x113` lines in the debug trace are a BTA event number, not the ACL reason.)

### 4.6 H09: watchdog (debug image)

`h09-75-cdbg.txt` (`0x75`, command at 8.00 s):

```
 8.00 debug: setting the HID congested flag
 8.01 send refused (status 1 reason 8), gap now 12 ms  ... 24, 48, 96, then 100 (8.97)
 9.74 watchdog: link stuck, repair: HID congested flag was set, cleared, power manager looked fine (state 0x00
 9.74 watchdog: hid layer: flags 0x3F conn state 4 device state 1, ctrl cid 0x0041 intr cid 0x0040
 9.74 watchdog: l2cap: controller window 9 of 9 buffers, link known: 0 in flight of quota 9, partial 0, state
10.09 no refusal for 400 ms, gap back to 50 ms ; 10.50 -> 25 ; 10.90 -> 12 ; 11.30 -> 6
```

(The firmware cuts each LOG at 120 bytes including the `I (ms) app: ` prefix; Rust must cut the same way.) Repair
**1.74 s after the command**, no drop, STATUS stays 4. Accepted per second: 18 refused in the second of the flag, then
`rep 1` (s10), 23 (s11), 101 (s12), 125 (s13): reports flow again right after the repair, the rate is full after the
gap has halved back to 6 (about 3.3 s after the command). Steady state afterwards (debug image enqueue is slower: it
carries the trace):

```
[14s] st=4 rep 125 ref   0 in 250 | wait   66/  78 us enq 3838/9720 us | sniff  0.00 ms | gap 6 (eff 6) mode 1 gyro 2 allow_sniff 0
[15s] st=4 rep 125 ref   0 in 250 | wait   67/  83 us enq 3739/10512 us | sniff  0.00 ms | gap 6 (eff 6) mode 1 gyro 2 allow_sniff 0
[16s] st=4 rep 125 ref   0 in 250 | wait   67/  78 us enq 3841/9119 us | sniff  0.00 ms | gap 6 (eff 6) mode 1 gyro 2 allow_sniff 0
```

`h09-74-cdbg.txt` (`0x74`, 40 s persistent fake, command at 8.00 s):

```
 8.00 debug: persistent fake for 40 s
 9.63 watchdog: link stuck, repair: HID congested flag clear, power manager was stale (state 0x05, interval 0,   (+1.63 s)
 9.63 watchdog: hid layer: flags 0x3F conn state 4 device state 1, ctrl cid 0x0041 intr cid 0x0040
 9.64 watchdog: l2cap: controller window 6 of 9 buffers, link known: 3 in flight of quota 9, partial 0, state
10.61 watchdog: no report accepted for 2500 ms, dropping the link (1)                                           (+2.61 s)
10.70 acl disconnected, reason 0x116 ; RUMBLE neutral ; STATUS 2
13.42 STATUS 3, connected to 48:F1:EB:24:BE:F7
15.13 watchdog: link stuck, repair: ... (second strike, repair again, interval 24)
16.11 watchdog: link stuck again, restarting the firmware                                                       (+8.11 s)
16.11 RUMBLE neutral ; 16.55 RUMBLE neutral ; 16.55 procon-bridge 0.3.0 boot, reset reason 3
21.50 STATUS 4 (streaming again after the restart, 4.95 s after the boot line)
```

The board came back to streaming on its own (bond intact).

### 4.7 H10: congested-flag fixes (debug image)

`0x76` at 4 s and 8 s: `debug: stale-flag fixes OFF`, `debug: stale-flag fixes on`. With the fixes on (the default),
the five `0x77` of section 4.5: **5 of 5** reconnect, 0 stuck, 0 BUSY. (The fixes-OFF reproduction was not run: it
can leave the link stuck and is only "should".)

### 4.8 H20: debug trace (debug image)

`BT_*` `D`/`I` lines flood the log from boot and from each connect; in `h05-77-2-cdbg.txt` streaming starts at 11.96
and the last `BT_L2CAP`/`BT_BTC`/`BT_HCI` `D` line is at 14.63 s (2.67 s after `handshake done`), after which only `W` lines (`hcif mode change ...`)
appear, and the next `0x77` or watchdog repair starts the trace again. The flood at each connect overruns the 12 KB
ring: `dbg: N log lines dropped (ring full)` appears about 1970 times per reconnect (11013 lines dropped in
`h05-77-2-cdbg.txt`, all between 11.50 s and 14.51 s, i.e. during set-up and the first 2.6 s of streaming) and **never**
in steady state (`h09-75-cdbg.txt` has none). So on the C debug image the trace of a connect is incomplete by design;
for Rust, a steady count outside a connect is the failure, a burst at the connect is the same as C.

### 4.9 H17: long run (release image, 30 min, `h17-c-30min.txt`)

`headless --port COM3 --seconds 1800`, real Omega at 250 Hz, release image, defaults. **The C baseline did not pass
"no drop" in this run**:

- Seconds 3 to 1195 (1193 s) are clean: accepted min 124, mean 125.0, max 126, refused 0, INPUT 250.0/s, gap 6, sniff
  0.0 ms, wait avg 0.129 ms, enqueue avg 2.093 ms (peak 7.01 ms), PC avg 0.017 ms (max 0.395), RTT mean 1.164 ms.
- At about 1196 s the **Switch terminated the link**: `acl disconnected, reason 0x113` (remote user terminated),
  STATUS 2, then `disconnected` and five printed `connect failed (status 1)` lines (the firmware prints the first
  three failures and then every tenth). No STATS for 264 s (seconds 1199 to 1462), then the ESP32 reconnected **by
  itself with no pairing** (`connected to 48:F1:EB:24:BE:F7`, full handshake, `handshake done, streaming 0x30: min
  gap 6 ms, mode 1`), STATUS 4, and `sniff 24 slots although refused: clearing the link policy again (try 1)` resolved
  in one try; `rep 2`, `38`, `84`, then 125/s from second 1466 to the end (1800 s).
- No restart (no boot line), no `watchdog:` line. The cause of the Switch's drop is not known: nothing in this session
  touched the Switch or the Omega; the Switch 2 was on its charger on the home screen (the user is next to it and could
  have used it, or its screen-off / auto-standby could have acted; unknown). WP16 must treat a Switch-initiated drop
  in a 30 min run as possible on **C itself**: judge the Rust run by the same measure (does it come back by itself and
  with what delay), and run the 30 min twice if the first has a drop.
- Whole-run summary (includes the outage): `pad reports 449909 (249.9/s)`, `pc avg 0.018 ms p99 0.039 max 0.554`,
  `serial RTT 17552 pongs avg 1.16 ms max 1.53`, `esp32 (1534 STATS): reports/s avg 125 refused total 3 ... wait avg
  0.14 max 5.61 ms enqueue avg 2.10 max 7.01 ms`.
- A second 30 min attempt (`procon_input`, every LOG line, `h17-c-30min-b.txt`) stopped after 43 s with
  `serial error: failed to write whole buffer`: another process on the PC (a `headless --port COM3 --seconds 3600`
  writing `C:\t\hw\user-c.txt`, not started by WP15) opened COM3 at that moment. WP15 then left COM3 alone. The 43 s that
  ran were clean (STATUS 4 throughout, 124.8 accepted/s, refused 0).
- C has no `stack hw` and no `hot allocs` lines (grep of `firmware/src` finds none): those H17 checks are N/A for C
  and only measured on the Rust debug-log image.

### 4.10 H18, H19

H18 not forced. H19: `headless` does not print every ESP32 LOG line, so the proof is indirect: INPUT frames reached the
firmware at 250/s for the whole 300 s run (mean 250.0, per-second STATS "in" 249 to 251) and for 1193 s of the 30 min
run (mean 250.0), with no dip; and the raw `procon_input` / `fw.py` logs of all other runs (about 12 minutes of
streaming at 125 to 250 INPUT/s) contain **no** `link: dropped` or bad-CRC line (`link: dropped %u bad-crc %u
bad-header %u stalled in 5s` is printed every 5 s only when non-zero). A dedicated 5 min `procon_input` run with all
LOG lines was not made (COM3 was taken, section 4.9). WP16 should run one on C and one on Rust back to back.

### 4.11 C facts from the orchestrator's user session (2026-12-01, after WP15)

- **H11, sleep:** the Switch 2 power button gives `acl disconnected, reason 0x113`, with no `sub 0x06` and no "Switch asked to
  disconnect". The firmware goes to `connecting`, then `connect failed (status 3)` twice, then `(status 1)` repeated. The
  paging does **not** wake the console. After the user wakes it with its power button, the ESP32 reconnects by itself. So
  the idle/give-up path is never triggered on a Switch 2 sleep. Log: `C:\t\hw\user-c.txt`.
- **H12, Disconnect Controllers:** Settings, Controllers and Sensors, Disconnect Controllers gives a plain `acl disconnected,
  reason 0x113` with no VC unplug. The ESP32 keeps the host and keeps paging, so it is not discoverable and "Pro Controller"
  cannot appear on Change Grip/Order until a Pair (COMMAND 0x01) is sent. Logs: `pair-c.txt`.
- **H03, H04, pairing:** the C pairing lines were captured live, as 3.3 predicted: `class of device 0x002508 (want
  0x002508)`, `btm: disc 2 inq 18/2048 conn 1 page 18/2048 cod 0x002508`, `hci 0x0C19 status 0x00: 03`, `hci 0x0C38 status
  0x00: 01`, `hci 0x0C39 status 0x00: 01 33 8B 9E`, `hci 0x0C23 status 0x00: 08 25 00`. The Switch paired it with no L+R,
  from Change Grip/Order (once even without opening that screen, because it still knew the address). STATUS 4 came about 6 s
  after Pair. Logs: `pair-c.txt`, `pair2-c.txt`.
- **H17, C:** at about 20 min of the 30 min run the console auto-slept (confirmed by the user): that explains the 264 s without
  STATS and the `reason 0x113` of 4.9. The first 600 s are clean and are the C reference for the 10 min Rust run.

## 5. H21: touchpad offsets, Omega 1B1C:3A29 (done)

Capture `C:\t\hw\touch.txt` (not committed): 18754 reports of 64 bytes, report ID 1, 75 s with one finger dragging, then
two fingers, then clicks. Block layout of one touch point: `contact byte` (bit 7 = no finger, low 7 bits = tracking
id), then x (12 bit) and y (12 bit) in three bytes; two points 4 bytes apart. The timestamp is at report bytes 28 to 31
(`fc 32 07 01` in the first report), so the block starts at byte 32 or 33.

| Offset (report byte, ID included) | active points decoded | out of range (x > 1919 or y > 1079) |
|---|---|---|
| 31 | 37119 | 28919 |
| **32 (common +31, `TouchLayout::DualSenseEarly`)** | **8044** | **0** |
| 33 (standard DualSense, common +32) | 20287 | 15509 |

At byte 32 every active point lies in x 0..1919, y 0..1079; reports with two active points: 1976 (the second finger
decodes cleanly there); touchpad click: byte 10 bit 1 (`0x02`), 3 rising edges in the capture. The standard offset 33
produces out-of-range garbage in 76 % of the points. **Result: 1B1C:3A29 uses the "one byte early" layout.** Re-checked
independently by WP15 with a separate script over the same capture (numbers above are the re-run, identical to the
orchestrator's).

Change made: `app/crates/bridge-core/src/parse.rs`, `TOUCH_QUIRKS` row `((0x1B1C, 0x3A29), TouchLayout::DualSenseEarly, true)`
(was `false`), the test `touch_quirk_table_covers_the_scuf_and_stays_inside_the_known_devices` now expects
`touch_verified`, and the sentence in `app/README.md` ("a best guess until it is checked") says it was checked. Step 6 of WP15
(touchpad joystick in a game) needs the user: section 7.

## 6. H22: board detection and flashing (done)

`flash_cli --port COM3 --detect` (chip still running C 0.2.0):

```
chip: ESP32 v3.1, 4MB, 2 cores
mac: 28:05:a5:e2:d6:5c   crystal: 40 MHz   features: WiFi, BT, Dual Core, 240MHz, VRef calibration in efuse, Coding Scheme None
boards that fit: esp32-devkit
```

`classify` picks `esp32-devkit` (the only board that fits). The command returns after 6.9 s (reset into the bootloader,
read, hard reset); the port (a CP210x, it stays enumerated) can be opened again 90 ms after it returns. The staged
folder is `manifest.json` schema 2, `impl c`, version `0.3.0`, git `d7ca66d`, protocol 2, one board.

`flash_cli --dir <stage> --board auto --port COM3` plan and result (C 0.3.0 over the old 0.2.0, 24.3 s):

```
write bootloader.bin  at 0x00001000    18320 bytes
write partitions.bin  at 0x00008000     3072 bytes   (unchanged, skipped on the chip)
write firmware.bin    at 0x00010000   584000 bytes
nvs kept: 0x9000..0xf000, never written (the pairing survives)
phy_init kept: 0xf000..0x10000, never written
```

After the flash: boot INFO with implementation C, 0.3.0, esp32-devkit, rev 301, BD `7C:BB:8A:13:D7:21`; reconnect to the
bonded Switch with no pairing; STATUS 4 at 4.65 s; COMMAND 0x03 answered with the INFO frame while streaming (no
reboot). The same flash path swapped C release for C debug and back (H23 first half): both reconnected without pairing.

## 7. Needs the user (for WP16, with the C baseline for each)

1. **Pairing session (H03, H04, H12), user on the Switch 2.** Sequence: with the C firmware first, send Pair
   (COMMAND 0x01; **this erases the bond**); the user opens Home, Controllers, Change Grip/Order and leaves the screen
   open; on request presses L+R on the controller (hold L+R on the SCUF). Capture the live C lines of section 3.3 and
   `python tools/bt_inquiry.py --find "Pro Controller"` (exit 0, CoD 0x002508) before the Switch pairs. Then the same
   with Rust. Removing (unpairing) the controller in the Switch's controller settings must give
   `Switch unplugged us; waiting for pairing` (H12). **Do the Rust pairing only after the C run, and keep the NVS
   backup: a fresh pairing replaces the stored bond.** (The C baseline of H12 needs the same two steps on C first.)
2. **Sleep and wake (H11).** The user presses the Switch Power button once (sleep), waits 60 s while the capture checks
   there is no paging, then wakes it by pressing a button on the SCUF; then again with the Switch left asleep for more than 30 s
   after the press (expect `no reconnect after 30 s: idle until a button is pressed`). Capture this on **C first**
   (STATUS 0 and the lines `sub 0x06`, `Switch asked to disconnect`, `acl disconnected, reason 0x..`,
   `disconnected, Switch asleep: idle until a button is pressed`), then on Rust.
3. **Rumble (H13).** The user opens Settings, Controllers and Sensors, Test Vibration (or any game with rumble) so RUMBLE
   frames arrive; the Omega has no motors, so only the frames in the log count.
4. **Gyro (H14).** The user opens the controller test screen (Settings, Controllers and Sensors, Calibrate Motion Controls /
   test) or a motion-aim game, leaves the SCUF flat for 20 s (no drift) and turns it 90 degrees slowly and quickly; modes
   `gyro=2/1/0` compared as in LATENCY.md section 5.
5. **Touchpad as a stick in a game (WP15 step 6).** The user plays a camera-on-right-stick game with Settings, Touchpad set to
   Joystick (defaults: right stick, power curve 1.5, sensitivity 1.0) and says whether the defaults are usable.
6. **Console powered fully off (optional S13 look).** Hold Power, Turn Off, then on, with a stored host: the manager must
   page and reconnect with no pairing (`HW-PARITY-INPUTS.md`, S13).

## 8. Final state of the board after WP15

C 0.3.0 release image flashed (`firmware.bin` sha256 `9836fa63...`), bonded to the Switch 2, settings reset to gap 6 /
mode 1 / gyro 2 / sniff 0 (NVS keys `c_*` erased by `cfg 0xFF`), reconnects by itself and streams STATUS 4. Every
process of WP15 has ended and none holds COM3. At the end of the session a `headless --port COM3 --seconds 3600`
(started at 15:09:40 by a PowerShell, writing `C:\t\hw\user-c.txt`) holds COM3; it is not WP15's and was left alone.
The Procon Bridge app is still stopped.

## 9. Files WP15 touched

`docs/PARITY.md` (new), `app/crates/bridge-core/src/parse.rs` (the 3A29 quirk row, comment and test),
`app/README.md` (one sentence). Nothing committed or pushed.

## 10. Rust column (WP16)

| ID | Rust 0.4.0 result | Pass |
|---|---|---|
| H01 | INFO and boot LOG as C (one extra-line difference fixed); STATUS 4 at 3.9 to 4.8 s | pass |
| H02 | bond and `bd addr` kept, `gap=8` survives a reboot | pass |
| H03 | same lines as C after Pair (CoD 0x002508, `hci` 0x0C19, 0x0C38, 0x0C39, 0x0C23) | pass |
| H04 | Switch paired, handshake, streaming with LED 0x01; "Pro Controller" on Change Grip/Order with no L+R | pass |
| H05 | 10 of 10 reach STATUS 4, no `0x113` | pass |
| H06 | 125.1/s, 0 refused, wait 0.136, enqueue 1.792, RTT 1.173 | pass |
| H07 | 4: 191.6/s; 6: 125.2/s; 8: 109.0/s (C 114.4) | 6 pass, 4 info, 8 accepted deviation (12.2) |
| H08 | 63.9/s and 1.67 refused/s in sniff; enforcement in one try | pass |
| H09 | `0x75` repair +1.60 s; `0x74` repair +1.63, drop +2.61, restart +7.9 s | pass |
| H10 | `0x76` toggles; 5 of 5 `0x77` reconnect | pass |
| H11 | `sub 0x06`, idle, `reason 0x116`; a button press retries; connects and streams once the user wakes the Switch | pass (parity); cannot wake Switch 2 |
| H12 | `reason 0x113`, `connecting`, `connect failed`; as C, Pair needed | pass (parity) |
| H13 | the Omega has no motors; frame forwarding covered by the automated logs | N/A |
| H14 | in game: no drift, 90 degree turn gives about 90 | pass |
| Touchpad joystick in a game | defaults and other curves, works well | pass |
| H15 | all replies and persistence as C | pass |
| H16 | mean 1.173 ms, p99 1.40, max 1.72 | pass |
| H17 | 10 min release and 10 min debug clean; hot allocs +0; `hciT` 408 B free in the debug build | pass, `hciT` accepted deviation (12.2) |
| H18 | not forced | info |
| H19 | 5 min at 250 Hz, no `link: dropped` | pass |
| H20 | trace stops 2.6 to 2.7 s into streaming, resumes on a drop; needed a shim fix | pass |
| H21 | done in WP15 | pass |
| H22 | `--board auto`, NVS kept, INFO without reboot | pass |
| H23 | Rust to C to Rust, both reconnect without pairing | pass |
| H24 | after merge: smoke test of the merged bundle | open |

`Parity: PASS (2 accepted deviations, H24 after merge)`

## 11. WP16 session (Rust 0.4.0 on the same board)

### 11.1 What ran

| What | Value |
|---|---|
| Date | 2026-12-01, same board, same bond, same Switch 2 and Omega as section 1; run lengths capped at 10 min by the user |
| Source | main `d7ca66d` plus the WP15 files plus the WP16 changes of 11.7 (nothing committed); build tag `d7ca66d-dirty` |
| Release image | `firmware.bin` 821744 bytes, sha256 `0ef012bc85c67c99299fa46c25f36f09904c17308ea6445856bda979a007fffd`, partitions `a11982a2...` (the C one), staged with `stage --impl rust`, flashed with `flash_cli --board auto`, no NVS erase |
| Debug-log image | `firmware.bin` 997584 bytes, sha256 `ac95aa27b1be2a3e23e56487b852666ab886b5eff6c87c2093839598a084026d`; flashed from the raw folder (the stage example never bundles a debug build); INFO flags `0x03`, capabilities `0x0003` |
| Comparison on C | the C 0.3.0 images of WP15 (`stage-c`, `stage-cdbg`) flashed during H23; gap 4/6/8 and H19 re-run on C the same day, 4.11 and 11.3 |
| Raw logs | `C:\t\wp16\*.txt` (not committed): `boot-r.txt`, `boot2-r.txt`, `h05-*`, `h06-r.txt`, `h07-*`, `h08-*`, `cfg-r.txt`, `h09-*`, `h10-*`, `h17-*`, `h19-*`, `h23-*`; tools as WP15 plus `fw250.py` (250 Hz INPUT sender that keeps every LOG line) |
| Final state of the board | Rust 0.4.0 release image, bonded, reconnects by itself and streams, defaults gap 6 / mode 1 / gyro 2 / sniff 0, nothing holds COM3 |

`procon_input` stops after 35 to 45 s with `serial error: failed to write whole buffer` on its own, with nothing else
holding COM3 (two runs now, and WP15's 43 s run); it is a PC-side tool problem, not the firmware, and WP15's guess about
another process was probably wrong. H19 therefore used `fw250.py`.

### 11.2 K6 happened: the global critical section cost 100 us per report (fixed)

First Rust run (esp-idf-hal's `critical-section`, a recursive FreeRTOS mutex): H06 wait avg 0.285 ms against 0.132 on C
(gate 0.145), gap 8 gave 99.9/s, gap 4 163.9/s. A probe in the send task (removed again) showed the wake itself costs 27 us
and the stack call 65 us, but the pass **before** the stack call took 165 us (C: 70 us for the whole wait). The pass takes the
one global lock about a dozen times. Fix: `firmware-rs/src/platform/espidf/critical.rs`, a `critical_section::Impl` on one IDF
spinlock (`xPortEnterCriticalTimeout` / `vPortExitCritical`, interrupts masked, the C firmware's `portENTER_CRITICAL`), and
`esp-idf-hal` without its `critical-section` feature. Every closure given to `Shared::with` in `procon-fw-core` was read: they
copy at most 48 bytes and call no stack, NVS or UART function, so a masked section is safe. Result: pre-call 62 us, H06 wait
0.136 ms. `opt-level = 3` for `procon-fw-core` was tried before and after and changes nothing worth having (wait 0.217 with the
mutex, gap 8 109.8/s with the spinlock); not kept.

### 11.3 H07 gap 8: still 4.7 % below C (open)

| Run | gap 4 /s | gap 6 /s | gap 8 /s | wait avg at gap 8 |
|---|---|---|---|---|
| C, WP15 | 205.1 (3 refused) | 125.0 | 114.3 | 0.381 ms |
| C, same day (H23) | 189.8 (24 refused) | 125.0 | 114.4 (113 to 116) | 0.330 ms |
| Rust, mutex lock | 163.9 | 125.1 | 99.9 | 0.430 ms |
| Rust, spinlock (kept) | 191.6 (0 refused) | 125.2 | **109.0 (107 to 111)** | 0.367 ms |
| Rust, spinlock, `opt-level = 3` | | 125.1 | 109.8 | 0.371 ms |

At gap 8 a report goes out when the gap timer fires; if the frame is then older than the 600 us alignment age
(`PROCON_ALIGN_MIN_AGE_US`) the send waits for the next INPUT (12 ms period instead of 8). The Rust timer path is about 40 us
slower than C's (wait 0.367 against 0.330), so more reports land past 600 us: about 29 % of the reports at 12 ms against 19 % on C (from the rates). The cause of
the 40 us is not found (same `esp_timer` task, same notification; the Rust side goes through esp-idf-svc's timer closure and
the 6-lock pass). Gap 6 (the default) and gap 4 are at or above C. Proposed next step if gap 8 matters: create the
`esp_timer` directly with a C callback that notifies the task (no Rust closure), then re-measure; or shorten the pre-call
pass further. Gap 8 is not the default; the call whether this blocks parity is the orchestrator's.

### 11.4 Bug found and fixed: the debug build had no trace at all (H20)

`debug_hook.c` tested `#if CONFIG_PROCON_DEBUG_LOG` before anything included `sdkconfig.h`, so the shim compiled to stubs
in the debug image: no `BT_*` lines, no `dbg_log` task (`stack hw` showed `dbg_log -`). Fix: `#include "sdkconfig.h"` first in
`debug_hook.c` (and `bt_shim.c`, which tests the same macro). The first-run debug image of the Rust firmware, and any CI debug
artifact built before this, has no trace.

### 11.5 H17 stack and allocation numbers (debug image, 600 s, `stack hw` every 60 s)

```
stack hw: link_rx 3676 bt_send 3608 bt_mgr 5612 bt_status 2604 dbg_log 2740        (bytes never free, least free)
stack hw: BTC_TASK 5676 BTU_TASK 3208 hciT 408 esp_timer 3932 main 6088
hot allocs: 10 (+0), 610 s streaming, heap 122648 free 105148 min, intr cut 0       (+0 at all 10 reports)
```

Every task is above 1 KB except `hciT`: 408 bytes free of its fixed 2560 (IDF 5.5: `2048 + BT_TASK_EXTRA_STACK_SIZE`, not
configurable). In the debug build the trace hook (`vsnprintf` into a stack line buffer, the same hook as the C debug build)
runs on that task; the release build has no hook and its `hciT` work is the IDF's plus one queue push, so release has more room,
but it cannot be measured (no report in release). Strictly the gate "every N above 1024" fails for the debug image; the
C debug build has the same hook and the same stack and has no report to compare.

### 11.6 Other differences from C (cosmetic or none)

- Two extra boot lines `hci 0x0C1A status 0x00:` (the answers of the scan-enable cycle, which C sends with no callback):
  fixed in `Bridge::on_hci_result`, test `s09_a_cod_without_the_limited_bit_is_rewritten_and_the_scan_relatched`.
- The `cod 0x... -> 0x002508` line shows `0x001F00` or `0x000508` (C always `0x000508`): the manager's first pass can come
  before BTM holds the CoD set at registration. No effect: the CoD ends at `0x002508`.
- The first watchdog repair after a connect says `power manager was stale (state 0x00 ...)`, the second `looked fine`. C does
  the same after a fresh boot (`h09-75c-cdbg.txt`); the C baseline line "looked fine" came after earlier `0x77` runs.
- Debug-build `0x77` run 4: one `connect failed (status 3)` before the reconnect (C: none in 5). Not stuck, one retry.
- INFO carries the build tag (`d7ca66d-dirty`, 7 and 13 bytes in the two builds) and flags 0x02 for a dirty tree; C has none.

### 11.7 Files WP16 changed

`app/crates/procon-fw-core/src/bridge/events.rs`, `.../mgr.rs` (hci `0x0C1A` answers not logged), `.../tests/sim.rs` (assertion);
`firmware-rs/src/platform/espidf/critical.rs` (new), `.../mod.rs`, `firmware-rs/Cargo.toml` and `Cargo.lock` (own
critical section, `critical-section` direct dependency, esp-idf-hal without the feature); `firmware-rs/components/procon_bt_shim/debug_hook.c`,
`bt_shim.c` (`sdkconfig.h`); docs: `firmware-rs/README.md`, `firmware-rs/HW-PARITY-INPUTS.md`, `THIRD_PARTY.md`,
`app/crates/procon-fw-core/Cargo.toml` (comment), this file. `cargo test --workspace` (in `app/`) and the firmware-rs
`clippy -D warnings` and `fmt --check` (release and debug-log) are green. `docs/V2-DESIGN.md` (K6, section 3.6) was
updated afterwards to describe the IDF spinlock critical section (`critical.rs`).

## 12. User session (Rust 0.4.0 release image) and verdict

### 12.1 Results

The orchestrator ran this with the user on the Rust 0.4.0 release image; the logs are `user-rust.txt` and `pair-rust.txt`
(not committed).

| ID | What happened on Rust | Verdict |
|---|---|---|
| H11 sleep / wake | The Switch sent `sub 0x06` (`Switch asked to disconnect`). The firmware went idle (`disconnected, Switch asleep: idle until a button is pressed`), then `acl disconnected, reason 0x116`. A Scuf button press moved it to `connecting`, followed by `connect failed (status 1)` x2 because the Switch was still asleep. When the user woke the Switch with its power button, it connected and streamed. The controller cannot wake the Switch 2 on either firmware (the paging does not wake the console). In the C session the Switch dropped with `0x113` and sent no `sub 0x06`, so the difference is on the Switch side. Both end states are correct. | pass (parity); known limitation: cannot wake Switch 2 |
| H12 Disconnect Controllers | `acl disconnected, reason 0x113`, then `connecting` and `connect failed`. As on C: no VC unplug, the host is kept, the firmware is not discoverable until Pair. | pass (parity); known limitation: the user needs Pair from the PC. Follow-up feature: L1+R1 while not connected puts the ESP32 into pairing mode (planned in the app) |
| H03, H04 pairing | After Pair the lines equal C: `class of device 0x002508 (want 0x002508)`, `btm: disc 2 inq 18/2048 conn 1 page 18/2048 cod 0x002508`, `hci 0x0C19 ... 03`, `0x0C38 ... 01`, `0x0C39 ... 01 33 8B 9E`, `0x0C23 ... 08 25 00`. The Switch paired, the handshake ran and it streamed with LED 0x01. "Pro Controller" showed on Change Grip/Order automatically, no L+R needed. | pass |
| H13 rumble | The SCUF Omega has no motors. RUMBLE frame forwarding is covered by the automated logs on both firmwares. | N/A |
| H14 gyro | In game with the new app: no drift, a 90 degree turn gives about 90 degrees. | pass |
| Touchpad joystick mode in game (WP15 step 6) | With the defaults (right stick, power 1.5, sensitivity 1.0) and other curves tried: works well. | pass |
| H24 merged bundle | Smoke test of the merged bundle (the app flashes the bundled Rust firmware). | after merge |

### 12.2 Accepted deviations

Both were accepted by the user and the orchestrator.

1. **H07 at gap 8:** 109.0/s on Rust against 114.4/s on C (section 11.3). Gap 8 is not the default; the default gap 6 is
   equal (125.1 against 125.0).
2. **Debug-only `hciT` stack:** 408 bytes free, under the 1 KB gate (section 11.5). The release build is unaffected.

### 12.3 Verdict

`Parity: PASS (2 accepted deviations, H24 after merge)`
