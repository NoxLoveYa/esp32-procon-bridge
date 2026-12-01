# PC bridge: Scuf (PS5 mode) -> ESP32

Part of [esp32-procon-bridge](../README.md) ([firmware half](../firmware/README.md),
[architecture](../docs/ARCHITECTURE.md), [latency test plan](../docs/LATENCY.md)).

Reads a DualSense / DualSense Edge / DualShock 4 style HID gamepad on Windows,
converts it to Nintendo Switch Pro Controller values (buttons, sticks, gyro, accelerometer)
and streams them over serial to the ESP32 firmware. The serial format is fixed in
[`../docs/PROTOCOL.md`](../docs/PROTOCOL.md).

> **Status: experimental.** Unit tested without hardware, and the Scuf Omega HID side was measured
> on a PC. The whole chain is not yet verified on a real Switch 2.

> **Reference implementation.** The everyday way to use the bridge is the [Procon Bridge desktop app](../app/README.md).
> This Python bridge stays as the reference command-line tool and as the oracle the app is tested against: the
> app's Rust tests replay golden vectors generated from these modules (`app/tools/golden`), and CI fails when the
> two disagree. It gets bug fixes; new behaviour is built in the app first and, when it changes something both
> do (protocol, conversion, IMU), the same pull request updates this code and regenerates the goldens.
> The app and this bridge cannot hold the COM port at the same time.

## Install

Python 3.12. Developed and used on Windows; the unit tests also run on Linux (CI).

```powershell
git clone https://github.com/NoxLoveYa/esp32-procon-bridge.git
cd esp32-procon-bridge
pip install -r pc/requirements.txt pytest
python -m pytest pc          # optional self-test, no hardware needed
```

## Find the COM port

Plug in the ESP32 board, then:

```powershell
python pc/bridge.py --list
```

It lists HID game controllers (with `VID:PID` and which report layout it will use) and serial
ports. The ESP32's CP210x / CH340 port is marked `<- likely ESP32 USB-serial`. Device Manager
> Ports (COM & LPT) shows the same. If `--port` is left out and exactly one CP210x/CH340 port
exists, it is used.

## Run

```powershell
python pc/bridge.py --port COM5
```

| Option | Meaning |
|---|---|
| `--port COM5` | ESP32 serial port (921600 baud, fixed). Auto-picked when there is one CP210x/CH340. |
| `--list` | List HID game controllers and serial ports, then exit. |
| `--raw` | Hex-dump HID reports and parsed values (~4 per second); needs no serial port. For debugging an unknown adapter. |
| `--pair` | After the serial port opens, wait for the first `STATUS` frame, then send COMMAND 0x01 every 500 ms until `STATUS` shows `pairing` (state 1), for at most ~10 s. The ESP32 forgets the stored Switch and becomes discoverable. If it is not confirmed the program says so and tries again when the serial link reconnects. |
| `--layout positional\|label` | Face button layout, see below. Default `positional`. |
| `--vidpid VVVV:PPPP` | Open this HID device (hex) instead of the known Sony IDs. |
| `--format dualsense\|ds4` | Force the report layout. Without it: by VID:PID, else guessed from the first reports. |
| `--no-rumble` | Never write output reports to the controller. |
| `--deadzone 0` | Radial stick deadzone as a fraction of full deflection. Default 0, because the Switch applies its own deadzone. |
| `--trigger-threshold 30` | L2/R2 analog value (0-255) at which ZL/ZR counts as pressed. |
| `--set KEY=VALUE` | Tune the ESP32 at run time, repeatable (see "Runtime tuning"). |
| `--set-only` | With `--set`: send the settings, print the replies and exit. Needs no controller. |
| `--latency` | Run normally and print one latency line per second (see "Latency test mode"). |
| `--latency-seconds N` | Implies `--latency`; exit after N seconds and print a summary. |
| `--no-serial` | Dry run: read and convert the pad, encode the INPUT frames and drop them. Needs no ESP32; with `--latency` it measures the PC side alone. |
| `--write-timeout S` | Serial write timeout, default 0 (the write returns at once). Try 0.01 if the port reports write errors. |

The program prints the detected controller, the ESP32 `STATUS` changes (state names and
player LEDs: `#` solid, `*` flashing, `-` off) and the ESP32 `LOG` lines. If the controller
or the serial port disappears it says so and reconnects by itself. Stop with Ctrl+C.

Opening the serial port can reset some ESP32 boards. The program keeps DTR/RTS low to avoid
this, but if the board reboots, wait a second or two; the boot text at 115200 baud is ignored.

First pairing: start the bridge with `--pair`. It prints `pairing confirmed` once the ESP32
reports `pairing`; then open the Switch's Controllers > Change Grip/Order screen and wait
for the `STATUS` to go to `connected`.

## Input loop and latency

The input thread blocks in `hid read(n, 8 ms)`. `hid_read_timeout` returns the moment a report
arrives, so there is no polling and no sleep anywhere in the loop. For every report it parses,
converts, encodes and writes one INPUT frame to the serial port at once; there is no send-rate
cap and no batching (a Scuf Omega in PS5 mode sends 250 reports/s, so 250 INPUT frames/s). If the
pad is quiet for 8 ms the last state is sent again. The serial RX (STATUS, LOG, STATS, PONG) is
read by its own thread, so it never delays an input. The port is opened with `write_timeout=0`,
so `write()` returns as soon as Windows has queued the bytes, with no flush wait. Because the
write may still be pending when `write()` returns, the last 16 written frames are kept
referenced (a pending overlapped write never sees its buffer freed), and the return value is
checked: a zero or short write is counted and shown as `WRITE FAILS n` in the `--latency` line
and in the summary.

On Windows the process is set to HIGH priority class, the input thread to TIME_CRITICAL, the
timer resolution to 1 ms (`timeBeginPeriod(1)`) and the Python GIL switch interval to 0.5 ms
(`sys.setswitchinterval`, default 5 ms) so the RX and reporter threads hand the GIL back to the
input thread quickly; the first output line says what applied. The per-second `--latency` line
does no sorting and the summary (with its percentiles) is computed only at exit, after the input
loop has been told to stop. The per-report work is table driven (stick lookup table, CRC-8
table, one `struct` call for the IMU, button and stick bytes built once per report); measured PC
time is below.

All loop timing uses `time.perf_counter()`: `time.monotonic()` only ticks every 15.6 ms on
Windows. The HID device stays in blocking mode and the loop never calls `read(n, 0)`.

### Latency test mode

```powershell
python pc/bridge.py --port COM5 --latency                        # until Ctrl+C
python pc/bridge.py --port COM5 --latency --latency-seconds 60   # then a summary
python pc/bridge.py --no-serial --latency --latency-seconds 10   # PC side only, no ESP32
```

One line per second:

```
[  7s] | pad 250/s int 4.000 ms (sd 0.03 max 4.17) | pc avg 0.031 max 0.070 ms | rtt avg 0.65 min 0.55 max 0.90 ms (1-way 0.33) | esp rep 250 ref 0 in 251/s wait 0.30/1.20 ms enqueue 2.10/4.10 ms sniff 10.0 ms cfg gap=8 mode=1 gyro=2 sniff=1 | est 2.76 ms
```

When the firmware has backed its gap off under congestion, the config reads `gap=8 (eff 32!)`:
8 is the configured gap, 32 ms the effective gap in use (STATS offset 24).

| Part | Meaning |
|---|---|
| `pad` | HID reports per second, mean interval, its standard deviation and the longest interval. |
| `pc avg/max` | Time from `hid.read` returning to `serial.write` returning (parse, convert, encode, write). |
| `rtt` | PING/PONG round trip, one PING every 100 ms. The PING is written first, in the same write as the following INPUT frame ([`PROTOCOL.md`](../docs/PROTOCOL.md)), so the ESP32 can answer it before that INPUT has finished arriving. `1-way` is RTT/2. |
| `esp` | The ESP32's last STATS: `rep` 0x30 reports accepted, `ref` refused or congested, `in` INPUT frames/s, `wait avg/max` INPUT arrival to the send call, `enqueue avg/max` send call to the stack's send-report event (the time to enqueue into the stack's L2CAP, **not** air transmission), `sniff` interval in ms (0 = active mode) and the current config. In the config, `gap=8 (eff 32!)` means the effective gap after congestion back-off differs from the configured one. |
| `WRITE FAILS n` | Only shown when non-zero: n serial writes returned 0 or fewer bytes than given in that second. |
| `est` | pc avg + RTT/2 + esp wait avg + esp enqueue avg: pad report until the report is handed to the Bluetooth stack. |

`est` is a lower bound, not an end-to-end delay. It does **not** include the Bluetooth controller
queue, sniff-interval waits, Bluetooth air time or Switch-side processing, and not Scuf to dongle
(about 4.4 ms per gamepadla) or the display either. The 240 fps camera test in [`docs/LATENCY.md`](../docs/LATENCY.md)
is the only end-to-end figure. `rtt` and `esp` read `n/a` until the ESP32 answers (STATS only come
while the Switch is connected; a STATS frame that is not 26 bytes, from an older firmware, is
ignored with one warning). Measuring costs the input loop two list appends per report; printing
runs on another thread. The summary prints the configured gap with the highest effective gap seen
(`gap=8 (eff 32!)`) and, when there was any back-off, how many STATS showed one.

### Runtime tuning

```powershell
python pc/bridge.py --port COM5 --set gap=8 --set mode=1 --set gyro=2 --set sniff=1
python pc/bridge.py --port COM5 --set gap=6 --set-only          # send, print, exit
python pc/bridge.py --port COM5 --set reset --set-only          # back to the config.h defaults
```

| Key | Values | Meaning (PROTOCOL.md 0x13) |
|---|---|---|
| `gap` | 1..100 | Minimum gap between Bluetooth 0x30 reports, ms. |
| `mode` | 0, 1 | 0 fixed cadence at the gap; 1 send when an INPUT arrives, rate-limited by the gap. |
| `gyro` | 0, 1, 2 | Gyro scaling: 0 none, 1 scale by elapsed/15 only when elapsed > 15 ms, 2 always. |
| `sniff` | 0, 1 | 0 refuse Bluetooth sniff mode, 1 accept it. The firmware applies a change at once on the live link when it can; if STATS still shows a nonzero sniff interval after `--set sniff=0`, tap EN on the ESP32 to reboot it (it keeps its settings, reconnects to the Switch, and the bridge resyncs by itself). |
| `reset` | | Every key back to the firmware default. |

The CONFIG frames are sent after the first STATUS frame (also after a serial reconnect, until
they went out once). The firmware answers each with a `cfg` LOG line, which is printed as
`[esp32] cfg 1=8` (`cfg <key> rejected` when out of range). Values are checked on the command
line first. The firmware saves them in NVS, so they survive reboots. See [`docs/LATENCY.md`](../docs/LATENCY.md) for a
test plan.

### Measured on the Scuf Omega receiver (no ESP32)

`python pc/bridge.py --no-serial --latency --latency-seconds 10`, Windows 11, Python 3.12, receiver in
PS5 mode (1B1C:3A29), 2469 reports in 10 s:

```
pad reports: 2469 (246.9/s)  interval avg 3.997 ms  sd 0.107  p99 4.103  max 4.214
pc processing: avg 0.031 ms  p99 0.062  max 0.158   (hid.read returned -> serial.write returned)
```

`--no-serial` builds the INPUT frame but does not write it, so the real number also contains the
`WriteFile` call, which could not be measured without a COM port.

## Supported controllers

Detected by VID:PID, otherwise by report content:

| Device | VID:PID | Layout | Reports |
|---|---|---|---|
| DualSense | 054C:0CE6 | dualsense | USB 0x01 (64 B), Bluetooth 0x31 |
| DualSense Edge | 054C:0DF2 | dualsense | same |
| DualShock 4 v1 / v2 | 054C:05C4 / 054C:09CC | ds4 | USB 0x01 (64 B), Bluetooth 0x11 |
| DS4 USB wireless adapter | 054C:0BA0 | ds4 | same |
| Scuf Omega wireless receiver, PS5 mode | 1B1C:3A29 | dualsense | USB 0x01 (64 B), 250 Hz |

An adapter with another VID:PID that passes a DualSense- or DS4-shaped report through works
with `--vidpid VVVV:PPPP` (and `--format` if the guess is wrong). A controller in Xbox or
generic-gamepad mode does not: it has a different report format and no PlayStation IMU.

**Scuf Omega** (receiver in PS5 mode, 1B1C:3A29): it enumerates with a gamepad interface
(usage page 0x01, usage 0x05) and two vendor interfaces (0xFF42 sends nothing, 0xFFF0 gives read
errors). Without `--vidpid` only the gamepad interface is opened. The pad has no rumble motors,
so no output report is ever written to it (this is automatic; `--list` shows
`(no rumble motors)`). In PC mode the receiver is 1B1C:3A2A, a 14-byte XInput-like report with
no IMU: not supported, use PS5 mode for gyro.

USB or Bluetooth is taken from `bus_type` in `hid.enumerate()` (hidapi 0.14+; `--list` shows
it). Without it (older hidapi, or the bus reported as unknown) the program guesses from the
report ID of the first reports.

The factory IMU calibration is read from the pad at start (DualSense feature report 0x05,
DS4 feature 0x02 over USB / 0x05 over Bluetooth, chosen by the bus above). If that fails,
nominal scales (gyro 1/16 dps and accel 1/8192 G per LSB) are used and a one-line note says so.
The Scuf Omega receiver does not serve feature report 0x05 (`get_feature_report` returns a read
error, also for 0x09 and 0x20), so it always runs on the nominal scales.

## Button mapping

Default `positional`: the face buttons keep their physical place.

| PlayStation | Switch (`positional`) | Switch (`--layout label`) |
|---|---|---|
| Cross (bottom) | B | A |
| Circle (right) | A | B |
| Square (left) | Y | X |
| Triangle (top) | X | Y |
| L1 / R1 | L / R | same |
| L2 / R2 (analog >= threshold, or the digital bit) | ZL / ZR | same |
| Create / Share | Minus | same |
| Options | Plus | same |
| PS | Home | same |
| Touchpad click | Capture | same |
| L3 / R3 | Left / Right stick click | same |
| D-pad | D-pad | same |
| Mic mute | not mapped | |

Scuf back paddles in PS5 mode report as normal buttons, so they need nothing extra.

Sticks: 0..255 (up = 0, center 128) -> 12-bit, center 2048, up = larger. Full deflection maps
to 2048 ± 1792 (0x700, the firmware's stick calibration), clamped to 0..4095, so the extremes
are 256 and 3840. The radial deadzone (`--deadzone`, default 0) is rescaled so the output
starts at 0 at the deadzone edge.

## Gyro and accelerometer

Each INPUT frame carries 3 IMU samples 5 ms apart, oldest first, at t-10 ms, t-5 ms and t, where
t is the time of the newest pad sample. The window is anchored to the newest sample, not to a
fixed grid, so the newest value sent is exactly the newest value the pad produced and the PC adds
no IMU delay. The two older samples are linearly interpolated from the pad's stream. If the
stream stalls (no new sample for 20 ms of wall time since the last arrival) the window moves on
with the wall clock (never backward), the last **accel** is held and the **gyro is 0** in all 3
samples: a held gyro value would read as a constant rotation and keep turning the Switch's
camera. A report with the same sensor timestamp **and** the same gyro/accel values as the one
before is a repeat, not a new sample (the Scuf Omega receiver re-sends its last report byte for
byte while the pad is off), so a pad that repeats for more than 20 ms counts as stalled too. The
IMU values are part of that test so that an adapter with a constant timestamp field but a live
IMU is not mistaken for a stalled pad. Each report is
placed in time by the pad's own sensor timestamp (DualSense u32 in 1/3 µs, DS4 u16 in 16/3 µs),
so reports drained from the OS queue in one burst keep their real spacing. The offset between
the pad clock and the PC clock follows the lowest latency seen in each 128 reports, in both
directions, so a pad clock that runs a few tens of ppm slow or fast does not drift away from
arrival time. A DS4 stall longer than half a counter wrap (about 175 ms) only resyncs the
offset. If the timestamp does not behave (constant, jumps, or a rate that disagrees with the PC
clock), the program drops it and uses the arrival time from `perf_counter()` instead.

After the pad's factory calibration the values are converted with this table (derivation and
sources are in the header of `convert.py`):

| Pro Controller axis | from PlayStation axis | meaning of + |
|---|---|---|
| X | -z | toward the triggers (away from the player) |
| Y | -x | to the left |
| Z | +y | up, out of the buttons |

Then, as on a real Pro Controller, the sensor frame is tilted 9.67° about Y (PROTOCOL.md
"IMU convention"): `X' = X*cos(t) - Z*sin(t)`, `Z' = X*sin(t) + Z*cos(t)`, `t = 9.67°`. A pad
lying flat therefore reads accel **(-688, 0, 4038)**, not (0, 0, 4096); the same value (with
gyro 0) is the neutral sample.

The same table and rotation apply to accel and gyro. Units: accel 4096 LSB per G (±8 G), gyro
14.2842 LSB per dps (70 mdps per digit, calibration coefficient 13371 / 936).
Sources: Linux `drivers/hid/hid-nintendo.c` (axis comment, `JC_IMU_ACCEL_RES_PER_G`),
dekuNukem `imu_sensor_notes.md`, SDL `SDL_hidapi_switch.c` (Pro -> SDL axis conversion),
SDL `SDL_hidapi_ps4.c` / `SDL_hidapi_ps5.c` and Linux `hid-playstation.c` (PlayStation
axes and calibration). The ESP32 must report the default IMU calibration (accel coefficient
0x4000 / origin 0, gyro coefficient 13371 / offset 0) in its emulated SPI flash for these
scales to be interpreted correctly by the Switch.

## Rumble (best effort)

`RUMBLE` frames carry the Switch's 8 HD-rumble bytes. Each actuator is decoded to an
amplitude 0..1 with the tables in dekuNukem `rumble_data_table.md` (the louder of the high
and low band), then the left actuator drives the large motor and the right actuator the
small motor of the controller, with USB output report 0x02 (DualSense) or 0x05 (DS4).
A non-zero rumble is refreshed every 250 ms. Controllers without motors (the Scuf Omega) get no
output reports at all. The motors are set to zero at once when a
`STATUS` frame reports any state other than `streaming` (state 4: Bluetooth link to the Switch
dropped, firmware restarted, Switch forgotten), when the ESP32 goes silent for 3 s, or when
the program ends. (The firmware also sends the neutral rumble pattern on disconnect, which
decodes to zero.) The frequency part of HD rumble is ignored.

Not implemented: **output reports over Bluetooth** (they need a CRC32 and a different
layout). On a Bluetooth connection (by `bus_type`) rumble is skipped and the program says so.
`--no-rumble` turns rumble off entirely.

## Troubleshooting an unknown adapter

1. `python pc/bridge.py --list`. Note the `VID:PID` of your controller. If it is not there,
   check Device Manager > Human Interface Devices.
2. `python pc/bridge.py --raw --vidpid VVVV:PPPP` (add `--format ds4` or `dualsense`).
   For each print you get the report ID and length, a hex dump, the bytes that changed since
   the last print, and the parsed values.
3. Press one button at a time and watch which byte changes; move one stick; tilt the pad
   flat, then on its side, and watch the `raw accel` and the converted `switch: ... accel=`.
4. Resting flat the converted accel must be about `(-688, 0, 4038)`. If the values look
   shifted or nonsense, the layout is wrong: try the other `--format`.
5. "not parsed" or an unexpected report ID (for example 0x00 and 14 bytes) means the
   controller is not in a PlayStation mode, or the adapter uses its own report format;
   this program cannot read that.

Other problems:

- *"waiting for a controller"*: not found by the known Sony IDs. Use `--list`, then `--vidpid`.
- *"cannot open COMx"*: another program holds the port (serial monitor, flasher), or the
  board is unplugged. It retries every second.
- *Buttons right but Switch inputs swapped*: use `--layout label`.
- *`--raw` shows the same bytes every time (constant sensor timestamp)*: the receiver is repeating its last frame because the Scuf is off, asleep or not linked to the receiver. Wake it and check that the timestamp (bytes 28..31) changes. While this lasts the bridge sends gyro 0 (and the last accel) to the Switch.
- *`WRITE FAILS n` in the latency line*: Windows refused or cut short n serial writes. Try `--write-timeout 0.01`, another USB port or a shorter cable.
- *`warning: STATS frame of 24 bytes ignored`*: the firmware is older than this PC app (STATS are 26 bytes now). Reflash it.
- *No `[esp32]` lines at all*: wrong port, or the firmware is not running. The firmware
  sends a `STATUS` frame once per second.

## Files

- `bridge.py`: command line, HID access, input loop, serial link (RX thread), `--set`, reconnects, Windows priorities.
- `latency.py`: `--latency` statistics, delay estimate, per-second line and summary.
- `protocol.py`: frames, CRC-8, INPUT/PING/CONFIG encoding, STATS/PONG decoding (PROTOCOL.md).
- `parsers.py`: DualSense / DS4 report parsing, IMU calibration, rumble output reports.
- `convert.py`: buttons, sticks, IMU (axis swap, tilt, newest-sample-anchored 3-sample window), rumble decode.
- `tests/`: `python -m pytest pc`. The loop tests run on a virtual clock and a fake HID device
  with hidapi's read semantics, so they are deterministic.
