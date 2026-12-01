# Controllers, button map, gyro and rumble

Part of [esp32-procon-bridge](../README.md) ([app](../app/README.md), [architecture](ARCHITECTURE.md),
[serial protocol](PROTOCOL.md)).

What the PC side (the Procon Bridge app and the `headless` example, both on `bridge-core`) does with a controller:
which devices it reads, how buttons, sticks and the IMU become Pro Controller values, and how rumble goes back.
This text comes from the reference documentation of the Python bridge that the app replaced (removed in 0.4; the
last revision is in git history at commit `8950b84`). The code is `app/crates/bridge-core/src/{parse,convert,imu,rumble,hid}.rs`.

## Supported controllers

Detected by VID:PID, otherwise by report content:

| Device | VID:PID | Layout | Reports |
|---|---|---|---|
| DualSense | 054C:0CE6 | dualsense | USB 0x01 (64 B), Bluetooth 0x31 |
| DualSense Edge | 054C:0DF2 | dualsense | same |
| DualShock 4 v1 / v2 | 054C:05C4 / 054C:09CC | ds4 | USB 0x01 (64 B), Bluetooth 0x11 |
| DS4 USB wireless adapter | 054C:0BA0 | ds4 | same |
| Scuf Omega wireless receiver, PS5 mode | 1B1C:3A29 | dualsense | USB 0x01 (64 B), 250 Hz |

An adapter with another VID:PID that passes a DualSense- or DS4-shaped report through works when you give its
VID:PID (the app's Settings > Devices, or `headless --vidpid VVVV:PPPP`) and, if the guess is wrong, the layout
(`--format dualsense|ds4`). A controller in Xbox or generic-gamepad mode does not: it has a different report
format and no PlayStation IMU.

**Scuf Omega** (receiver in PS5 mode, 1B1C:3A29): it enumerates with a gamepad interface (usage page 0x01, usage
0x05) and two vendor interfaces (0xFF42 sends nothing, 0xFFF0 gives read errors). Without a VID:PID override only
the gamepad interface is opened. The pad has no rumble motors, so no output report is ever written to it. In PC
mode the receiver is 1B1C:3A2A, a 14-byte XInput-like report with no IMU: not supported, use PS5 mode for gyro.

USB or Bluetooth is taken from `bus_type` in the HID enumeration. Without it (the bus reported as unknown) the
bridge guesses from the report ID of the first reports.

The factory IMU calibration is read from the pad at start (DualSense feature report 0x05, DS4 feature 0x02 over
USB / 0x05 over Bluetooth, chosen by the bus above). If that fails, nominal scales (gyro 1/16 dps and accel
1/8192 G per LSB) are used and a one-line note says so. The Scuf Omega receiver does not serve feature report 0x05
(`get_feature_report` returns a read error, also for 0x09 and 0x20), so it always runs on the nominal scales.

## Button mapping

Default `positional`: the face buttons keep their physical place. The app's Settings > Mapping (or
`headless --layout label`) switches to `label`.

| PlayStation | Switch (`positional`) | Switch (`label`) |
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

Sticks: 0..255 (up = 0, center 128) -> 12-bit, center 2048, up = larger. Full deflection maps to 2048 ± 1792
(0x700, the firmware's stick calibration), clamped to 0..4095, so the extremes are 256 and 3840. The radial
deadzone (default 0, because the Switch applies its own deadzone) is rescaled so the output starts at 0 at the
deadzone edge. The trigger threshold (default 30) is the L2/R2 analog value (0..255) at which ZL/ZR counts as
pressed.

## Gyro and accelerometer

Each INPUT frame carries 3 IMU samples 5 ms apart, oldest first, at t-10 ms, t-5 ms and t, where t is the time of
the newest pad sample. The window is anchored to the newest sample, not to a fixed grid, so the newest value sent
is exactly the newest value the pad produced and the PC adds no IMU delay. The two older samples are linearly
interpolated from the pad's stream. If the stream stalls (no new sample for 20 ms of wall time since the last
arrival) the window moves on with the wall clock (never backward), the last **accel** is held and the **gyro is
0** in all 3 samples: a held gyro value would read as a constant rotation and keep turning the Switch's camera. A
report with the same sensor timestamp **and** the same gyro/accel values as the one before is a repeat, not a new
sample (the Scuf Omega receiver re-sends its last report byte for byte while the pad is off), so a pad that
repeats for more than 20 ms counts as stalled too. The IMU values are part of that test so that an adapter with a
constant timestamp field but a live IMU is not mistaken for a stalled pad. Each report is placed in time by the
pad's own sensor timestamp (DualSense u32 in 1/3 µs, DS4 u16 in 16/3 µs), so reports drained from the OS queue in
one burst keep their real spacing. The offset between the pad clock and the PC clock follows the lowest latency
seen in each 128 reports, in both directions, so a pad clock that runs a few tens of ppm slow or fast does not
drift away from arrival time. A DS4 stall longer than half a counter wrap (about 175 ms) only resyncs the offset.
If the timestamp does not behave (constant, jumps, or a rate that disagrees with the PC clock), the bridge drops
it and uses the arrival time instead.

After the pad's factory calibration the values are converted with this table:

| Pro Controller axis | from PlayStation axis | meaning of + |
|---|---|---|
| X | -z | toward the triggers (away from the player) |
| Y | -x | to the left |
| Z | +y | up, out of the buttons |

Then, as on a real Pro Controller, the sensor frame is tilted 9.67° about Y ([PROTOCOL.md](PROTOCOL.md) "IMU
convention"): `X' = X*cos(t) - Z*sin(t)`, `Z' = X*sin(t) + Z*cos(t)`, `t = 9.67°`. A pad lying flat therefore reads
accel **(-688, 0, 4038)**, not (0, 0, 4096); the same value (with gyro 0) is the neutral sample.

The same table and rotation apply to accel and gyro. Units: accel 4096 LSB per G (±8 G), gyro 14.2842 LSB per dps
(70 mdps per digit, calibration coefficient 13371 / 936). Sources: Linux `drivers/hid/hid-nintendo.c` (axis
comment, `JC_IMU_ACCEL_RES_PER_G`), dekuNukem `imu_sensor_notes.md`, SDL `SDL_hidapi_switch.c` (Pro -> SDL axis
conversion), SDL `SDL_hidapi_ps4.c` / `SDL_hidapi_ps5.c` and Linux `hid-playstation.c` (PlayStation axes and
calibration). The ESP32 must report the default IMU calibration (accel coefficient 0x4000 / origin 0, gyro
coefficient 13371 / offset 0) in its emulated SPI flash for these scales to be interpreted correctly by the
Switch.

## Rumble (best effort)

`RUMBLE` frames carry the Switch's 8 HD-rumble bytes. Each actuator is decoded to an amplitude 0..1 with the
tables in dekuNukem `rumble_data_table.md` (the louder of the high and low band), then the left actuator drives
the large motor and the right actuator the small motor of the controller, with USB output report 0x02 (DualSense)
or 0x05 (DS4). A non-zero rumble is refreshed every 250 ms. Controllers without motors (the Scuf Omega) get no
output reports at all. The motors are set to zero at once when a `STATUS` frame reports any state other than
`streaming` (state 4: Bluetooth link to the Switch dropped, firmware restarted, Switch forgotten), when the ESP32
goes silent for 3 s, or when the bridge ends. (The firmware also sends the neutral rumble pattern on disconnect,
which decodes to zero.) The frequency part of HD rumble is ignored.

Not implemented: **output reports over Bluetooth** (they need a CRC32 and a different layout). On a Bluetooth
connection (by `bus_type`) rumble is skipped and the bridge says so. The rumble switch in Settings turns rumble
off entirely.

## Troubleshooting an unknown adapter

1. Note the `VID:PID` of your controller in the app's Devices list (or `headless --list`). If it is not there,
   check Device Manager > Human Interface Devices.
2. Give the app (or `headless --vidpid VVVV:PPPP`, with `--format ds4` or `dualsense`) that VID:PID. The Controller
   view shows the raw report and the parsed values.
3. Press one button at a time and watch which byte changes; move one stick; tilt the pad flat, then on its side,
   and watch the raw accel and the converted accel.
4. Resting flat the converted accel must be about `(-688, 0, 4038)`. If the values look shifted or nonsense, the
   layout is wrong: try the other format.
5. "Not parsed" or an unexpected report ID (for example 0x00 and 14 bytes) means the controller is not in a
   PlayStation mode, or the adapter uses its own report format; the bridge cannot read that.

Other problems:

- *"waiting for a controller"*: not found by the known Sony IDs. Use the Devices list, then a VID:PID override.
- *"cannot open COMx"*: another program holds the port (serial monitor, flasher, `headless`), or the board is
  unplugged. The app retries every 2 s.
- *Buttons right but Switch inputs swapped*: use the other face-button layout.
- *The raw report shows the same bytes every time (constant sensor timestamp)*: the receiver is repeating its
  last frame because the Scuf is off, asleep or not linked to the receiver. Wake it and check that the timestamp
  (bytes 28..31) changes. While this lasts the bridge sends gyro 0 (and the last accel) to the Switch.
- *Bad writes in the Latency section*: Windows refused or cut short serial writes. Try another USB port or a
  shorter cable.
- *A STATS frame of 24 bytes is ignored*: the firmware is older than the app (STATS are 26 bytes now). Reflash it.
- *No `[esp32]` lines at all*: wrong port, or the firmware is not running. The firmware sends a `STATUS` frame
  once per second.
