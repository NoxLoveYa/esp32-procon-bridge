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

> **Status: experimental. Built and unit tested on the host. On a real Switch 2 (Change Grip/Order
> screen) it is found, pairs, completes the handshake, reaches STATUS 4 (streaming) with player light 1,
> reconnects to the bonded console after a reset or a drop, and holds the link at 125 reports a second
> with none refused for 5 minutes at a time; nothing else is verified there (input accuracy and gyro in
> a game, long play, sleep and wake).** Hardware test results are welcome (see
> [`../docs/LATENCY.md`](../docs/LATENCY.md) and [`../CONTRIBUTING.md`](../CONTRIBUTING.md)). Read
> "Known limitations" before trusting any behaviour on a real console.

## Hardware

Any classic ESP32-WROOM-32 dev board with a USB-UART chip on UART0 (CP2102 or CH340), such as the
Elegoo ESP32 starter kit board. S2/S3/C3/C6 do **not** work: only the original ESP32 has
Bluetooth Classic.

## Build

PlatformIO, ESP-IDF 5.5 (platform `espressif32@6.13.0`, pinned: platform 7.x ships ESP-IDF 6 and a
different Bluetooth API), Bluedroid, Classic Bluetooth only.

```
pip install platformio
cd firmware
pio run                  # or: python -m platformio run
pio test -e native       # host unit tests (needs gcc on PATH)
```

The first build downloads the toolchain (about 1 GB). Settings that matter are in
[`sdkconfig.defaults`](sdkconfig.defaults); tunables (defaults of the run-time settings, task
priorities, UART latency, BD address prefix, colors, CoD) are in [`src/config.h`](src/config.h)
and can be overridden with `-D` in `platformio.ini` `build_flags`.

## Flash

```
pio run -t upload                          # auto-detects the port
pio run -t upload --upload-port COM5       # or name it
```

- Close the PC bridge app first: only one program may hold the serial port.
- If the upload cannot enter the bootloader, hold **BOOT**, tap **EN**, release BOOT, retry.
- `pio device monitor` is **not usable**. UART0 carries the binary bridge protocol, the IDF
  console is disabled (`CONFIG_ESP_CONSOLE_NONE`) and logs travel as `LOG` frames that the PC
  bridge prints. Reading the port with a terminal shows binary noise.
- `pio run -t upload` does not touch the NVS partition, so the stored Switch and the pairing keys
  survive a re-flash. `pio run -t erase` wipes them: pair again afterwards.

Upload speed is 460800. Raise `upload_speed` in `platformio.ini` if the board allows.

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

Next times: switch the Switch 2 on, power the ESP32. It knows the console's address (NVS key
`host`) and connects to it directly, the same thing a real Pro Controller does when you press a
button. The console must be awake. If it is not found, the ESP32 retries every 1.5 to 5 s and stays
connectable, so waking the console and pressing a button on the Scuf is enough.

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

Fix (`bt_btc.c`): set `BTM_ACL_LEGACY_AUTH_SELF` ourselves, so the control channel is accepted at once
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

**The watchdog** (`link_watch.c`, polled by the manager task every 200 ms) acts when fewer than 10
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

`esp32debug` is the normal firmware plus the Bluedroid trace of HCI, BTM, L2CAP, SDP, GAP, HID device,
BTA, BTIF and BTC at DEBUG level, written by the stack through `esp_log` and sent to the PC as `LOG`
frames (`src/debug_log.c`: an `esp_log_set_vprintf` hook formats into a 200-character buffer, copies
into a 12 KB ring buffer without waiting, and a low-priority task sends the lines; lines that do not
fit are dropped and counted: `dbg: N log lines dropped`). Settings: [`sdkconfig.debug`](sdkconfig.debug)
on top of `sdkconfig.defaults` (separate `sdkconfig.esp32debug`, so the normal build stays quiet), the
define `PROCON_DEBUG_LOG=1`.

```
pio run -e esp32debug -t upload --upload-port COM3
cd app; cargo run -p bridge-core --release --example headless -- --port COM3 --pair 2>&1 | Out-File -Encoding utf8 run.log     # PowerShell
```

The bridge prints every line as `[esp32] D (ms) BT_L2CAP: ...`; the firmware's own lines carry the
same stamp (`I (ms) app: ...`), so both interleave in order. What to read: `BT_L2CAP` connect requests
and `L2CA_ConnectRsp` results, `BT_HIDD hidd_l2cif_*` (accepted or rejected channels), `BT_BTM`
security (`btm_sec_execute_procedure`, `Start authentication`, `btm_proc_sp_req_evt`, link key type),
`BT_HCI` events and commands. The trace is switched on at boot and whenever a link drops or the
watchdog fires, and **off 2.4 s into streaming** (`debug_log_trace`): streaming at full rate used to
flood the ring buffer and congest the link. Expect noise lines (`BTM_ReadDiscoverability` every 200 ms:
the firmware's own CoD check). Delete `sdkconfig.esp32debug` after editing `sdkconfig.debug`. The log
level is INFO globally with the `BT_*` tags raised to DEBUG at run time: a DEBUG default level made the
firmware stay silent at boot (not investigated).

Extra COMMAND bytes exist in this build only (send them with `procon_input --command HEX@SECONDS`, see below):

| COMMAND | Does |
|---|---|
| 0x70 | graceful HID disconnect now (the ESP32 pages the Switch again after 1 s) |
| 0x72 | the same, and no paging for 20 s (tests whether the Switch pages by itself: it did not) |
| 0x77 | abrupt HCI disconnect of the ACL link, like the Switch's own drops |
| 0x71 | flips the link between "sniff allowed" and "sniff cleared" every 250 ms for 20 s (power-manager stress) |
| 0x73 / 0x74 | fake the power manager stuck in "pending" once / again after every repair for 40 s |
| 0x75 | set the HID layer's stale congested flag on the live link |
| 0x76 | toggle the stale-flag fixes off and on, to reproduce the bug they cure |

`-DPROCON_DEBUG_HOST_BYTES=0x48,0xF1,...` (for example through `PLATFORMIO_BUILD_FLAGS`) makes the debug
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
- Hard reset: `pio run -t erase`, then `pio run -t upload`.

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
| UART RX | RX FIFO full threshold 16 bytes and RX timeout 2 symbols (about 22 us) so a frame reaches the RX task right after its last byte; the task blocks for one byte (10 ms timeout), then reads whatever is already buffered without waiting; the driver is installed from the RX task, so its interrupt runs on core 1 |
| PING / CONFIG | PING is answered with PONG from the RX task the moment the frame is parsed (the clock is read with the TX lock held), before the send task is woken for any INPUT frame of the same serial read; CONFIG is validated, applied, saved to NVS by the manager task, and answered with a LOG line |
| STATUS | on every state change, on COMMAND 0x02, once a second; byte 1 is the last player-light byte the Switch set |
| INFO | protocol revision 2 (PROTOCOL.md 0x25): once at boot, right after the neutral RUMBLE and before the boot LOG lines, and on every COMMAND 0x03. Reports implementation 1 (C), firmware version 0.3.0, capabilities (Classic HID, plus debug commands in the debug build), chip, chip revision, Bluetooth address, board id `esp32-devkit` and an optional build tag. The address is the stack's own once Bluetooth runs, else the one stored in NVS, or zeros in the boot INFO of a very first boot (ask again with COMMAND 0x03). A firmware older than 0.3.0 answers COMMAND 0x03 with `command: unknown 0x03` |
| STATS | once a second while STATUS is 3 or 4: see "Reading STATS" |
| LOG | boot (version, reset reason, settings), Bluetooth setup (sleep disable and TX power results), BD address, class of device, link policy, first 40 subcommands per connection (SPI reads with address), connect/disconnect, ACL disconnect reason code, auth results, link power mode (one line per second, only when the number of sniff entries changed), sniff policy changes of the live link, sniff pause length, input active/neutral, gap back-off steps (`send refused (status S reason R), gap now N ms`, `no refusal for N ms, gap back to N ms`), watchdog lines, `cfg ...` answers |
| UART | 921600 8N1 on GPIO1/GPIO3. Resyncing parser on `A5 5A` with CRC-8, replays the buffer after a bad candidate so a frame hidden behind a false sync is still found, drops stalled partial frames after 50 ms, survives the boot ROM text |
| Sniff | sniff is always allowed while the link comes up (a Switch 2 drops a link whose sniff request is refused); with CONFIG key 0x04 = 0 (default) the link is made active once streaming starts and sniff is cleared in Bluedroid's per-peer link policy (`bta_sys_clear_policy`, from the BTC task), with a retry and a raw HCI Exit_Sniff_Mode when BTM does not wake the link; see "Sniff mode" |
| Stuck-link watchdog | the link is up and fewer than 10 reports were accepted in 1.5 s: repair the HID congested flag and the power-manager state; after 2.5 s drop the ACL link (the normal reconnect follows); after the second such drop without a streaming link in between (or after 4.5 s on one link), restart the firmware. See "Connected but nothing works" |

State numbers in `STATUS`: 0 idle (starting, failed, or asleep after the Switch asked to disconnect), 1 discoverable, 2 connecting to the stored
Switch, 3 connected and handshaking, 4 streaming 0x30.

## Low-latency design

Goal: the shortest delay from an INPUT frame arriving on the serial cable to the 0x30 report
going to the Switch, without reflashing to try other settings.

Path of one frame: UART RX FIFO -> RX task (core 1, priority 6) -> `bt_hid_on_input` stores and
time-stamps it; once the read is parsed (any PING of that read is answered first) `bt_hid_on_input_end`
notifies the send task with `xTaskNotify` -> send task (core 1, priority 8, so it preempts the RX
task at once) -> `esp_bt_hid_device_send_report` -> Bluedroid BTC task (core 0) -> controller.

"Send" in this firmware and in STATS means the stack accepted the report into its queue: the send
call returned and `ESP_HIDD_SEND_REPORT_EVT` came back with success. The "enqueue" times (STATS
offsets 10 and 12) are the stack's enqueue time into L2CAP, not air transmission: nothing in the
HID API reports when a report left the radio.

| Part | What it does |
|---|---|
| UART | FIFO full threshold 16 bytes, RX timeout 2 symbols: a 50-byte frame reaches the task about 22 us after its last byte, not after the driver defaults (120 bytes / 10 symbols). Values in `config.h` |
| Send mode 1 (default) | sends when an INPUT frame arrives. At most one report per min gap (default 6 ms): a frame that arrives inside the gap is sent when the gap ends, one that arrives after it is sent at once. With no new frame, a keep-alive of the old state goes out `max(gap, 15 ms)` after the last report (`PROCON_KEEPALIVE_MS`; a keep-alive due exactly at the gap's end would make this mode identical to mode 0) |
| Send mode 0 | fixed tick of the min gap, from `esp_timer` microseconds |
| Waiting | an `esp_timer` one-shot (microseconds) wakes the send task at the end of the gap or hold; a new INPUT frame or config change wakes it earlier. The wait is also bounded (`max(gap, wait) + 20 ms`), so a lost wake-up costs one pass. No polling, no FreeRTOS tick quantisation |
| Arrival alignment | see "Arrival alignment" below (`PROCON_ALIGN_TO_ARRIVAL`, default 1) |
| Back-off | congestion back-off by time, see "Congestion back-off" below. The handshake still runs at 66 ms. A CONFIG for key 0x01 ends a back-off |
| Failed send call | when `esp_bt_hid_device_send_report` itself returns an error (not a refusal event), the send task holds reports for 45 ms like after a refusal instead of retrying at once |
| Closing | a Switch sleep request (subcommand 0x06), a disconnect request, a forget, a virtual-cable unplug and `ESP_HIDD_CLOSE_EVT` set a "closing" flag (cleared by the next connection): no 0x30 is sent from then on, in particular before `esp_bt_hid_device_disconnect` is called, so a send cannot make the stack page the host by itself. A send call already inside the stack at that instant is the only one that can still slip through |
| Sniff pause | the first sniff entry of a connection, if it happens before streaming starts, holds reports for `PROCON_SNIFF_PAUSE_MS` (250 ms, `config.h`); a LOG line says how long they were really held. Later sniff entries (Bluedroid asks after every report) hold nothing and are only counted |
| Gyro | scaled by the real elapsed time (microseconds) since the last accepted report, see "IMU in the report" |
| Tasks | all firmware tasks on core 1. Core 0 holds the Bluetooth controller and the Bluedroid host tasks (BTC 18, BTU 19; `CONFIG_BTDM_CTRL_PINNED_TO_CORE=0`, `CONFIG_BT_BLUEDROID_PINNED_TO_CORE=0`) and the `esp_timer` task, so radio work never delays the UART or the send path |
| Bluetooth | max BR/EDR TX power (`esp_bredr_tx_power_set(N0, P9)`, +9 dBm), modem sleep off (`esp_bt_sleep_disable()`, `CONFIG_BTDM_CTRL_MODEM_SLEEP=n`, no `CONFIG_PM_ENABLE`) |
| Packet types | nothing to set: right after each ACL link comes up, Bluedroid (`btm_set_packet_types`) allows every type the controller supports, 3- and 5-slot and 2/3 Mbit EDR included, so a 0x30 report (48 + header = about 50 bytes) is not held to DH1 |
| Sniff | with CONFIG key 0x04 = 0 (default) the live link is made active once streaming starts and sniff is cleared in Bluedroid's per-peer link policy of that link; see "Sniff mode" |

### Congestion back-off

The stack refuses every `esp_bt_hid_device_send_report` while the L2CAP channel is congested
(`HID_CONN_FLAGS_CONGESTED`), so a spell of congestion gives a burst of refusals, one per attempt.
The back-off reacts to the spell, not to each refusal (pure logic in `pace.c`, `pace_backoff_*`):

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
`bt_hid_on_input`; when the gap and any hold have ended, a frame is pending and its age is at least
`PROCON_ALIGN_MIN_AGE_US` (600 us), it waits for the next INPUT, until
`min(P - age + 300 us, PROCON_ALIGN_MAX_DEFER_US)` (3500 us) at most. The next INPUT wakes the task
and goes out with an age near 0; with no INPUT, the deadline sends the pending frame. The cadence is
never faster than the gap. `test_pace.c` simulates it with 50..150 us of latency and 4 ms +-200 us
pad frames: the average carried age is about 0.35 ms (2.0 ms without alignment), the shortest
interval between sends exactly the gap, 229 reports per second instead of 246 (about 7% fewer: the
price of the correcting waits). With +-400 us of jitter the average rises to about 0.75 ms.
`PROCON_ALIGN_TO_ARRIVAL=0` turns it off. On the Switch 2 with a 6 ms gap the alignment sends every
second frame: 125 reports a second, the report 0.06 to 0.2 ms behind its frame.

The first proposal for this feature was a trigger at P/2 and a 2 ms deferral. The simulation shows
the age then saws between 0 and 2 ms (average about 1 ms) because of the drift, so the defaults are
the ones above; `-DPROCON_ALIGN_MIN_AGE_US=0 -DPROCON_ALIGN_MAX_DEFER_US=2000` restores that rule.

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
out of range falls back to its default. Defaults live in `config.h` (`PROCON_CFG_*`); a key never set
follows the default of the running build.

| Key | Meaning | Range | Default |
|---|---|---|---|
| 0x01 | min gap between 0x30 reports, ms | 1..100 | 6 |
| 0x02 | send mode: 0 fixed cadence of the min gap, 1 on INPUT arrival (rate-limited by the gap, keep-alive) | 0..1 | 1 |
| 0x03 | gyro scaling: 0 none, 1 elapsed/15 only above 15 ms, 2 always elapsed/15 | 0..2 | 2 |
| 0x04 | allow sniff: 0 stay active (sniff is accepted while the link comes up, then refused once streaming starts, and again after every reconnection), 1 keep the sniff the Switch asks for; applied at once to the live link (BTC task) | 0..1 | 0 |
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

### Measured on a Switch 2 (active link, `sniff=0`)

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

- `BTM_SetDefaultLinkPolicy` (config.h `PROCON_LINK_POLICY_NO_SNIFF`) only changes the policy the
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
  with the same bits. The call lives in `src/bt_btc.c`, the only file built with the bt component's
  private include directories (see `src/CMakeLists.txt`): real prototypes, `BTA_ID_HD` (20) from the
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
  about half of the reconnections). Every power command is then stored behind it for ever. The
  firmware checks every 200 ms (manager task): while sniff is refused and STATS shows a sniff
  interval, it clears the policy again, drops the stale marker and sends HCI Exit_Sniff_Mode itself
  (`bt_btc_force_active`); the controller's mode-change event then updates BTM. In every test one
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

## If the link congests

Symptoms: `refused` in STATS keeps going up, `send refused (status .. reason ..), gap now N ms` in
the LOG, the Switch drops the controller a few seconds after the handshake, `acl disconnected`
lines. Try, in order, each for a minute of play:

1. Raise the gap: key 0x01 = 8, 10, then 12 or 15 (a real Pro Controller sends every 15 ms).
2. Switch to the fixed cadence: key 0x02 = 0 (steadier spacing than on-arrival).
3. If the link is in sniff (STATS sniff interval not 0) although key 0x04 = 0, see "Sniff mode"; with
   sniff allowed (key 0x04 = 1) use a gap near the sniff interval.
4. Only then change the build: `-DPROCON_BT_TX_POWER_MAX=ESP_PWR_LVL_P3`, a longer
   `-DPROCON_SEND_BACKOFF_MS=...`.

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
  needs an `sdkconfig` change.

## Known limitations

Most of these are the things a hardware session must check.

1. **Little tested on a real Switch.** Pairing, the handshake, streaming 0x30, the reconnection of
   the bonded console after a reset or a drop (the ESP32 pages the Switch; the Switch never paged the
   bonded ESP32 in a 20 s test, only when a fresh pairing was open) and five-minute runs were done on
   a Switch 2; the rest comes from the reference implementations below plus ESP-IDF source reading.
   Build, host unit tests (parser, CRC, report logic, SPI image, config rules, send pacing and
   back-off and alignment, STATS, stuck-link watchdog, INFO packing: 150 cases; bt_hid.c, bt_btc.c, link.c and
   settings.c need ESP-IDF and are build-checked only) and static review are the rest. Not verified:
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
     (`btm_inq.c`, `BTM_SetDiscoverability`): `enforce_cod()` in `bt_hid.c` compares the BTM CoD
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
   congests") or set `-DPROCON_CFG_MIN_GAP_MS=30` as the new default. Watch the `acl disconnected,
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

## Source layout

```
src/protocol.h      constants of PROTOCOL.md
src/config.h        tunables and defaults of the run-time settings
src/crc8.[ch]       CRC-8 (poly 0x07)                           } pure C,
src/frame_parser.*  resyncing parser + frame encoder             } host-tested
src/spi_image.*     virtual SPI flash                            }
src/pro_report.*    0x30/0x21 reports, gyro scaling, subcommands }
src/rt_config.*     CONFIG keys: defaults, ranges, validation    }
src/pace.*          send timing: gap, keep-alive, ticks, holds,  }
                    congestion back-off, arrival alignment       }
src/bridge_stats.*  STATS counters + packing, send-call queue    }
src/link_watch.*    stuck-link watchdog stages                   }
src/info.*          INFO frame payload (protocol revision 2)     }
src/settings.*      run-time settings: atomics + NVS
src/link.*          UART0 driver, RX task, PONG, RUMBLE/STATUS/LOG/STATS/INFO TX
src/bt_btc.*        Bluedroid internals: run in BTC task, BTA link policy, BTM scan state and power-mode records, HID/L2CAP flags, raw HCI commands, mutual-authentication flag of the ACL link (built with the bt component's private includes)
src/debug_log.*     debug build only: esp_log trace as LOG frames
sdkconfig.debug     extra settings of the `esp32debug` env (Bluedroid trace levels)
src/bt_hid.c        Bluedroid HID device, pairing, reconnect, send task, watchdog
src/main.c          startup
test/               Unity tests, run with `pio test -e native`
../tools/bt_inquiry.py   PC-side Bluetooth inquiry check (Windows, ctypes)
../app/crates/bridge-core/examples/procon_input.rs   scripted INPUT source for hardware tests (no gamepad)
```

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
