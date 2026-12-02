# Bridge serial protocol (PC <-> ESP32)

Fixed contract between `app/` (the PC side, crate `procon-protocol`) and `firmware/` (ESP32 Pro Controller emulator).
Neither side changes it alone: a change to this file must update both halves (and their tests) in the same pull request.

## Revision history

| Revision | Firmware | Change |
|---|---|---|
| 1 | 0.2.0 and earlier | INPUT, COMMAND 0x01 and 0x02, PING, CONFIG, RUMBLE, STATUS, LOG, STATS, PONG |
| 2 | 0.3.0 | COMMAND 0x03 (request INFO) and the INFO frame 0x25, which reports board, version and implementation |

Compatibility rules:

- **INFO is optional for a firmware; a PC must work without it.** A firmware of revision 1 never sends INFO and logs
  `command: unknown 0x03` when it gets COMMAND 0x03. A PC that sends COMMAND 0x03 and sees no INFO treats the firmware
  as revision 1.
- A PC ignores frame types it does not know, so a new frame type never breaks an older PC.
- Fields of a frame are only appended in later revisions. A PC reads the fields it knows and ignores trailing bytes.

## Link

- ESP32 UART0 (the board's USB-serial chip, CP2102 or CH340), **921600 baud, 8N1**, no flow control.
- The ESP32 console/log output on UART0 is disabled; logs travel as `LOG` frames.
- The ESP32 boot ROM prints text at 115200 on reset; the receiver resyncs on the sync bytes and drops bad frames.

## Frame

```
+------+------+------+-----+-----------------+------+
| 0xA5 | 0x5A | type | len | payload (len B) | crc8 |
+------+------+------+-----+-----------------+------+
```

- `len`: payload length, 0..255.
- `crc8`: CRC-8, polynomial 0x07, init 0x00, no reflection, no final XOR, computed over `type`, `len` and `payload`.
- A frame with a bad CRC or unknown type is dropped silently (the firmware may send a `LOG` about it).

## PC -> ESP32

### 0x10 INPUT (len = 45)

The PC sends already-converted Switch-native values; the firmware copies them into its 0x30 reports untouched.

| Offset | Size | Field |
|---|---|---|
| 0 | 3 | Buttons, exactly bytes 3..5 of a Pro Controller 0x30 report (right, shared, left) |
| 3 | 3 | Left stick, Switch 12-bit packed |
| 6 | 3 | Right stick, Switch 12-bit packed |
| 9 | 36 | IMU: 3 samples, each `accel X, Y, Z, gyro X, Y, Z` as int16 little-endian, in Switch units and axes, oldest first |

Button bits:

- Byte 0 (right): Y 0x01, X 0x02, B 0x04, A 0x08, SR 0x10, SL 0x20, R 0x40, ZR 0x80
- Byte 1 (shared): Minus 0x01, Plus 0x02, RStick 0x04, LStick 0x08, Home 0x10, Capture 0x20, (unused 0x40), ChargingGrip 0x80
- Byte 2 (left): Down 0x01, Up 0x02, Right 0x04, Left 0x08, SR 0x10, SL 0x20, L 0x40, ZL 0x80

Stick packing (x, y each 0..4095, center 2048, up = larger y):

```
b0 = x & 0xFF
b1 = ((x >> 8) & 0x0F) | ((y & 0x0F) << 4)
b2 = (y >> 4) & 0xFF
```

IMU convention (both halves must match):

- Scale: accel 4096 LSB per G, gyro 13371/936 LSB per deg/s. The firmware's virtual SPI flash serves factory IMU calibration with origins 0, accel coefficient 0x4000 and gyro coefficient 0x343B (13371), so the Switch reads these scales exactly.
- Mounting tilt: like a real Pro Controller, the sensor frame is rotated 9.67 deg about Y, so a controller lying flat reads accel (-688, 0, 4038). The PC applies this rotation to accel and gyro after the PlayStation-to-Switch axis swap: `X' = X*cos(t) - Z*sin(t)`, `Z' = X*sin(t) + Z*cos(t)`, `t = 9.67 deg`. The firmware serves the matching 0x6080 horizontal offsets `50 FD 00 00 C6 0F`.
- Samples: the 3 samples are 5 ms apart and end exactly at the newest pad sample (t, t-5 ms, t-10 ms, interpolated), oldest first in this frame. The window is anchored to the newest sample, not to a fixed grid, so the PC adds no IMU delay. The firmware decides the order inside the 0x30 report.

The PC sends one INPUT immediately for every pad report (250 Hz for a Scuf Omega in PS5 mode), and resends the last state at least every 8 ms if the pad goes quiet. If the firmware gets no valid INPUT for 100 ms, it reports neutral: no buttons, sticks centered, gyro 0 and accel (-688, 0, 4038) for every sample.

INPUT is also how the firmware knows the PC is there (see "Firmware behaviour: host presence and standby"): the PC sends it only while a controller is connected and the bridge runs, and sends nothing, not even neutral frames, otherwise.

When the Bluetooth link drops, the firmware restarts or it forgets the host, the firmware sends RUMBLE with the neutral pattern `00 01 40 40 00 01 40 40`. The PC also stops the motors on any STATUS state other than 4.

### 0x11 COMMAND (len = 1)

| Value | Meaning |
|---|---|
| 0x01 | Forget the stored Switch and enter pairing (discoverable) mode |
| 0x02 | Request a STATUS frame now |
| 0x03 | Send an INFO frame now (revision 2). Frame: `A5 5A 11 01 03 D5` |

### 0x12 PING (len = 4)

An opaque 4-byte token. The firmware answers with PONG straight from the UART receive task as soon as the frame is parsed, so the PC can measure the serial round trip. When the PC writes a PING and an INPUT together, it writes the PING first.

### 0x13 CONFIG (len = 3)

`key (u8), value (u16 LE)`. Applies at once (key 0x04 on the live link too, and again after every reconnection), is saved to NVS and survives reboots. The firmware answers with a LOG `cfg <key>=<value>`, or `cfg <key> rejected` when out of range. Defaults come from the firmware's build-time tunables (`procon-fw-core` `tunables.rs`, formerly `config.h`).

| Key | Meaning | Range |
|---|---|---|
| 0x01 | Minimum gap between 0x30 reports, ms | 1..100 |
| 0x02 | Send mode: 0 = fixed cadence of the min gap; 1 = send on INPUT arrival, rate-limited by the min gap (a frame that arrives inside the gap is sent when the gap ends), plus a keep-alive `max(min gap, 15 ms)` after the last send when no INPUT arrives (`PROCON_KEEPALIVE_MS`) | 0..1 |
| 0x03 | Gyro scaling: 0 = none; 1 = scale by elapsed/15 only when elapsed > 15 ms; 2 = always scale by elapsed/15 (elapsed = real time since the last sent 0x30, capped at 100 ms) | 0..2 |
| 0x04 | Bluetooth sniff mode (power saving): 0 = always active (the firmware still accepts the sniff the Switch 2 requires while the link comes up and refuses it once streaming starts), 1 = keep the sniff the Switch asks for, 2 = auto: like 0 while the Switch only has this controller, like 1 when the Switch asks for a long sniff (Bluetooth headphones, another controller); see "Firmware behaviour: sniff, power saving auto". **Default 2** since firmware 0.5.1 (0 in 0.5.0 and older, which reject the value 2: `cfg 0x04 rejected`) | 0..2 |
| 0xFF | Reset every key to its build-time default | value ignored |

## ESP32 -> PC

### 0x20 RUMBLE (len = 8)

The 8 HD-rumble bytes from the Switch's latest output report 0x01 or 0x10 (left 4 bytes, right 4 bytes), sent when they change and with the neutral pattern on disconnect (see INPUT section).

### 0x21 STATUS (len = 2)

| Offset | Field |
|---|---|
| 0 | State: 0 = idle (also standby, see "Firmware behaviour: host presence and standby"), 1 = discoverable/pairing, 2 = connecting, 3 = connected (handshake running), 4 = connected and streaming 0x30 reports |
| 1 | Player LED byte last set by the Switch (subcommand 0x30 argument) |

Sent on every state change, on COMMAND 0x02, and once per second.

### 0x22 LOG (len = 1..255)

ASCII text, no terminator. The PC prints it.

### 0x23 STATS (len = 26)

Sent once per second while STATUS is 3 or 4. Every field is u16 little-endian and covers the last second.

| Offset | Field |
|---|---|
| 0 | 0x30 reports accepted by the stack |
| 2 | 0x30 reports refused or congested |
| 4 | INPUT frames received |
| 6 | Average wait from INPUT arrival to the send call of the report that carries it, us |
| 8 | Max of the same wait, us |
| 10 | Average time from send call to the stack's send-report event, us. This is the stack enqueue time into L2CAP, not air transmission |
| 12 | Max of the same, us |
| 14 | Current sniff interval in 0.625 ms slots, 0 = active mode |
| 16 | Current min gap, ms (key 0x01) |
| 18 | Current send mode (key 0x02) |
| 20 | Current gyro scaling (key 0x03) |
| 22 | Sniff setting (key 0x04): 0 always active, 1 allow, 2 auto |
| 24 | Effective gap in ms now in use, after congestion back-off (equals offset 16 when there is no back-off) |

### 0x24 PONG (len = 8)

The 4-byte PING token, then the ESP32's `esp_timer_get_time()` in us as u32 LE.

### 0x25 INFO (len = 20 + n + m, revision 2)

Which firmware is on the other end. Sent once at boot (after the neutral RUMBLE, before the boot LOG lines) and on every
COMMAND 0x03. `n` is the board id length (byte 18), `m` the build tag length (byte 19 + n).

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | INFO layout version, 1 |
| 1 | 1 | Implementation: 1 = C firmware, 2 = Rust firmware |
| 2 | 3 | Firmware version: major, minor, patch |
| 5 | 1 | Build flags: bit 0 debug build, bit 1 built from a dirty tree; other bits 0 |
| 6 | 2 | Capabilities, u16 LE: bit 0 Classic HID device (always 1), bit 1 debug commands 0x70..0x77, bit 2 status LED; other bits 0 |
| 8 | 1 | Protocol revision implemented: 2 |
| 9 | 1 | Chip: 0 = ESP32 (classic); other values are reserved for future families |
| 10 | 2 | Chip revision, u16 LE, major × 100 + minor (v3.1 = 301), from `esp_chip_info` |
| 12 | 6 | Bluetooth address, most significant byte first (as in the `bd addr` LOG line) |
| 18 | 1 | Board id length n, 1..32 |
| 19 | n | Board id, ASCII `[a-z0-9-]`, equal to the `boards/<id>` folder name |
| 19 + n | 1 | Build tag length m, 0..32 |
| 20 + n | m | Build tag, printable ASCII (git short sha, optional `-dirty`) |

Strings are not NUL-terminated. Later revisions only append fields: a PC reads the fields it knows, ignores trailing
bytes, and rejects an INFO shorter than `20 + n + m`.

Example, Rust firmware 0.4.0, board `esp32-devkit`, chip revision v3.1, Bluetooth address `7C:BB:8A:13:D7:21`, build tag `8950b84`:

```
A5 5A 25 27 01 02 00 04 00 00 01 00 02 00 2D 01 7C BB 8A 13 D7 21 0C 65 73 70 33 32 2D 64 65 76 6B 69 74 07 38 39 35 30 62 38 34 7A
```

Example, C firmware 0.3.0, same board and address, no build tag:

```
A5 5A 25 20 01 01 00 03 00 00 01 00 02 00 2D 01 7C BB 8A 13 D7 21 0C 65 73 70 33 32 2D 64 65 76 6B 69 74 00 C6
```

Both frames are test vectors in `procon-protocol` (`info::tests`) and were in the C firmware's Unity test (`test_info.c`, removed with the C firmware in 0.4.0; its cases are mapped in `procon-fw-core/UNITY_MAP.md`).

## Firmware behaviour: sniff, power saving auto

Key 0x04 is the setting. The firmware always accepts the Bluetooth sniff mode while the link comes up (a Switch 2 ends a link whose
sniff request is refused during set-up). Once streaming runs:

- **0 (always active)**: sniff is refused on the live link (the link policy is cleared) and a link that enters sniff anyway is forced
  active (LOG sniff N slots although refused: clearing the link policy again (try K)). 125 reports a second.
- **1 (allow)**: the sniff the Switch asks for is kept. A 24-slot (15 ms) sniff gives about 65 reports a second.
- **2 (auto, the default of 0.5.1)**: as 0 while the Switch only has this controller (it asks for 8 slots, 5 ms, and 125 reports a
  second hold). When the Switch needs the air time it asks for a longer sniff, 24 slots (15 ms), and ends the link a few seconds after
  the request is refused (acl disconnected, reason 0x113), again and again while Bluetooth audio plays. So:
  1. A sniff of **16 slots or more** (10 ms, build tunable PROCON_SNIFF_AUTO_MIN_SLOTS) is accepted for the rest of that link: no policy
     clear (or the clear is undone), no forced active mode. LOG sniff 24 slots: the Switch needs the air time (Bluetooth audio?),
     accepted (power saving auto). A shorter one is refused as with 0.
  2. Safety net: a link the Switch ends with reason 0x113 within 10 s (PROCON_SNIFF_DROP_WINDOW_MS) of a refused sniff counts (LOG
     The Switch ended the link N ms after sniff was refused (1 of 2), not for a sleep request, a release by the PC, or a link that
     accepted a long sniff). Two of them within 60 s (PROCON_SNIFF_STRIKES, PROCON_SNIFF_STRIKE_SPAN_MS) and sniff is accepted on
     every following link, whatever its interval (LOG sniff accepted on the next links: ... (power saving auto)). This is kept in RAM
     only; it ends with standby (the PC released the link), with a CONFIG of key 0x04 or 0xFF, with a restart, and when the Switch keeps
     the link active while streaming for 30 s (PROCON_SNIFF_ACTIVE_HOLD_MS; LOG power saving auto: sniff refused again (...)).
  3. When the Switch leaves sniff on its own the link simply runs active again: LOG link active again: full report rate. Auto never
     puts a link back into sniff, and each link decides again (it starts refused at the streaming start).
  A link in sniff carries one report per sniff interval at most (6 ms reports fill all 9 ACL buffers of the controller within 54 ms): while
  the link is in sniff, and for PROCON_SNIFF_PACE_HOLD_MS (1 s) after it left, the report gap is at least the interval (15 ms for 24 slots,
  about 65 reports a second; 8 slots is below the 6 ms minimum and changes nothing). Key 0 never paces. STATS byte 14 shows the interval.
  With sniff allowed (keys 1 and 2, not refused on the link) Bluedroid's own power manager is kept out of the link's mode changes: LOG
  pm: sniff is left to the Switch, our power manager makes no mode change (key 0x04 = 2). It asked for its own 10..18 slot sniff after
  every report and woke a 24-slot sniff of the Switch to get it; the Switch's requests are still accepted. A CONFIG that makes auto the key
  judges a link that already sniffs 16 slots or more at once (it was never judged, the mode change came under another key).
  A stuck link whose controller holds all its ACL buffers (window 0, all in flight) and returns none is restarted by the watchdog at 2.5 s
  (LOG watchdog: no report accepted for 2500 ms, the controller returns no packet: restarting the firmware): its HCI disconnect is never
  answered.

## Firmware behaviour: host presence and standby

No frame, field or revision changes: this is what the Rust firmware does with the frames above. The Switch must see a Pro
Controller only while the PC app runs with a controller connected, so the firmware ties its Bluetooth presence to INPUT.

- **Host present** = an INPUT frame arrived within the last `HOST_IDLE_MS` (build tunable `PROCON_HOST_IDLE_MS`, default
  2000 ms, `0` = always present, which is the behaviour of 0.4.0 and older; any other value must be 500 or more, the
  firmware build refuses a smaller one). The PC sends INPUT (250 Hz, or the 8 ms
  keep-alive) only while a controller is open and the bridge runs. It sends nothing with no controller, after Stop or
  after the controller is lost; closing the app closes the port. A PC that sends INPUT any other time defeats this.
- **Standby** = host absent: the firmware does not page the stored Switch, is not connectable and not discoverable, and
  reports STATUS 0. LOG `standby: waiting for input from the PC` at boot, `standby: no input from the PC for 2 s, not paging
  the Switch` when the host leaves while it pages, and also when it leaves while the firmware is idle because the
  Switch slept (see "Switch asleep" below). Half a second after every standby entry the firmware logs what the
  controller itself reports for Read Scan Enable, `hci 0x0C19 status 0x00: 00 `: nothing scans, which is the proof that the
  Switch cannot connect.
- **Boot** with a stored Switch and no INPUT: standby. The first INPUT frame leaves it: LOG `input from the PC: connecting
  to the Switch`, and the firmware pages the stored Switch as it always did (STATUS 2, 3, 4).
- **Host leaves while connected** (no INPUT for `HOST_IDLE_MS`): LOG `standby: no input from the PC for 2 s, Switch link
  released`; the firmware ends the ACL link with an HCI Disconnect (`acl disconnected` follows) and goes to STATUS 0. It
  sends no virtual-cable unplug and keeps the bond, so the Switch shows no controller and the next INPUT reconnects. The
  release is checked every 200 ms, so it happens 2.0 to 2.2 s after the last INPUT, and is repeated every second while the
  link stays up (from the third try the HID layer is asked to close the link as well: LOG `standby: Switch link still up,
  closing the HID link as well`). A link that is still up 10 s after the first try makes the firmware restart (LOG
  `standby: Switch link still up after 10 s, restarting the firmware`; after 2 s when the stack has no ACL record for it,
  LOG `standby: ACL disconnect not sent`): the bond is in NVS and the next boot starts from it, in standby or, with INPUT,
  paging. The stuck-link watchdog is off while a link is being released: no strike and no restart of its own.
- **A link that opens in standby** (a page that the Switch answers after the PC left, or the Switch paging first) is released
  at once, before anything is announced: LOG `standby: Switch link opened while the PC is absent, releasing it`, STATUS stays 0
  (no 3, no 4), no 0x30 report. It never replaces the stored Switch.
- **Switch asleep** (`sub 0x06`): unchanged. The firmware idles (STATUS 0) until INPUT with a button pressed arrives;
  INPUT frames alone, which arrive continuously, do not page the Switch. If the host also leaves, the firmware is in
  standby (not connectable) and returns to "asleep, connectable" when INPUT is back, still waiting for a button. A wake-up
  attempt (a button was pressed, the firmware pages for up to 30 s) that the PC leaves ends the same way: standby with
  `asleep` kept, because the button press that started the attempt was the last one.
- **Pairing mode** (COMMAND 0x01, or boot with no stored Switch) ignores host presence: discoverable (STATUS 1) until paired or
  cancelled. The link that pairing opens stays up until it has streamed once (STATUS 4), so the app sees the pairing end
  even with no controller; from then on the host rule applies. The Switch's own "remove controller" (a virtual-cable
  unplug, even in standby) is the same exemption: it forgets the bond (LOG `Switch unplugged us; waiting for pairing`), and
  the firmware is discoverable (STATUS 1) until it is paired again, with or without the PC, because there is no Switch left
  to hide from.
- **Older apps** keep working: they stream INPUT while they run with a controller, so the link lives only while they stream.

A PC may therefore see STATUS 0 with a running bridge and no controller (standby), and should say so ("connect a controller
to show up on the Switch") rather than call it an error.
