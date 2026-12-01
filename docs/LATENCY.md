# Latency test plan (hardware)

Part of [esp32-procon-bridge](../README.md). Results from this plan are the most useful
contribution right now: post them with the
[hardware test report](https://github.com/NoxLoveYa/esp32-procon-bridge/issues/new?template=hardware_test_report.yml)
issue form (see [CONTRIBUTING](../CONTRIBUTING.md)).

Goal: find the lowest-delay ESP32 setting that your Switch 2 link carries without refused
reports or drops, and check the gyro scale. About 30 minutes. You need the Scuf (PS5 mode) with its
receiver on the PC, the flashed ESP32 on USB, and the Switch 2 on a game or the controller test
screen.

Notation: `COM5` is the ESP32's port (the app's Devices list, or `headless --list`, shows it). The
commands below are the `headless` example of `bridge-core`, the app's bridge without a window; run them
from `app/` and write `HL` for `cargo run -p bridge-core --release --example headless --`. Close the
app first: only one program can hold the COM port. You can do the same in the app (Settings for the values,
Latency for the numbers and Copy summary); `HL` just prints the same per-second lines and a summary. Settings
are saved on the ESP32, so each `--set` stays until you change it. A run with `--seconds N` ends by itself and
prints the summary; without it, press Enter to stop.

What the numbers mean:

- `pc` is the PC's own time per report. Expect well under 0.3 ms.
- `rtt` is the serial round trip PC to ESP32 and back, `1-way` is half of it.
- `esp wait` is how long an INPUT sat in the ESP32 before the Bluetooth send call; `enqueue` is
  the time from the send call to the Bluetooth stack's send-report event. That is the time to
  **enqueue** the report into the stack (L2CAP), not the time on the air.
- `ref` is the number of Bluetooth reports the stack refused or found congested in that second.
  **0 is the goal.**
- `gap=8` is the configured minimum gap between Bluetooth reports. When the firmware has backed
  the gap off because the link was congested, the line reads `gap=8 (eff 32!)`: 8 is what you
  set, 32 ms is what the firmware actually used. The summary shows the highest effective gap seen
  and says how many STATS had one. **Any `(eff N!)` means that gap is too low for your link**:
  that run does not pass, whatever `ref` says.
- `est` = pc + RTT/2 + esp wait + esp enqueue. It is the delay from the pad report until the
  report is handed to the Bluetooth stack, a **lower bound**. It does **not** include the
  Bluetooth controller queue, sniff-interval waits, air time or Switch-side processing, and not
  Scuf to dongle (about 4.4 ms per gamepadla) or the display either. The 240 fps camera test
  (section 6) is the only end-to-end figure.
- `WRITE FAILS n` on a line (and `serial writes: n zero or short` in the summary) means Windows
  refused or truncated n serial writes: those INPUT frames never reached the ESP32. It should
  never appear; see "If something goes wrong".

## 1. Flash the firmware, then pair

1. Flash the firmware from the app (Firmware section, or *Flash from file* with a build folder; building it is in
   [`firmware/README.md`](../firmware/README.md)). If it cannot enter the bootloader, hold BOOT, tap EN,
   release BOOT, retry.
2. From `app/`: `HL --port COM5 --pair`. Wait until the board reports `pairing`.
3. On the Switch 2 open Controllers > Change Grip/Order. The bridge shows the state `streaming` once it is connected. See [`firmware/README.md`](../firmware/README.md) if it does not pair.
4. Wake the Scuf (move a stick) and check that the bridge named the controller
   (`1B1C:3A29 ... layout=dualsense USB`). If the app's raw report shows byte-for-byte identical
   reports forever, the pad is off or not linked to its receiver.

Check the serial link is alive: `HL --port COM5 --set reset --seconds 3` should print
`[esp32] cfg ...` lines. That also puts the ESP32 back on its defaults before you start.

## 2. Baseline with the defaults, 60 s, while playing

```powershell
HL --port COM5 --set reset --set gap=8 --set mode=1 --set gyro=2 --set sniff=1 --seconds 60
```

(That is the sniff-allowed baseline the firmware used before: gap 8, link in sniff. The firmware's
defaults are now gap 6 and `sniff=0`, section 4; on a Switch 2 the sniff-allowed link carried about 65
reports a second with 2 refused a second, the active one 125 with none.)

Play something that uses the sticks and buttons hard for the whole minute. Write down the summary
lines (pad reports/s, pc processing, serial RTT, esp32 refused total, wait and enqueue averages,
sniff interval, the effective gap, estimated delay) and **any link drop**: a `[esp32] state:` line
other than `streaming`, `controller lost`, or the game losing the controller. Put them in row 1
of the table below.

## 3. Lower the gap step by step

The gap is the minimum time between Bluetooth reports. A smaller gap means more reports per second
and a lower wait, until the link cannot carry it and reports get refused. Try
15, 12, 10, 8, 6, 4 in this order. For each value:

```powershell
HL --port COM5 --set gap=10 --seconds 120
```

Play the whole 2 minutes. A value passes when the summary shows `refused total 0`, no `(eff N!)`
next to the gap (the firmware did not back the gap off) **and** no link drop. Stop at the lowest
passing gap: that is your setting. If a value fails, go back to the last passing one
(`HL --port COM5 --set gap=<that> --seconds 3`) and use that.

Do not trust a single quiet second: read the `ref` column and the `gap=` field over the run, and
the `refused total` and the effective gap in the summary. Write the effective gap in the table's
`eff gap` column (the plain gap if it never differed).

## 4. Repeat without sniff mode

Sniff mode lets the Switch slow the Bluetooth link down to save power, which adds delay. Set it
off, then repeat step 3 at your chosen gap and at the next lower one:

```powershell
HL --port COM5 --set sniff=0 --set gap=8 --seconds 120
```

The firmware applies a `sniff` change at once on the live link when it can. The `sniff` figure in
the esp line must read 0.0 ms (active mode). If STATS still shows a nonzero sniff interval after
`--set sniff=0`, tap EN on the ESP32 to reboot it. It keeps its settings and reconnects to the
Switch, and the bridge resyncs by itself. Compare `est`, the esp wait and enqueue averages and
refused counts with the same gap at `sniff=1`. Keep `sniff=0` only if it is better and stays
stable for 2 minutes; some Switches drop more often in active mode. (The Switch 2 does not: with
`sniff=0` it ran 5 minutes at gap 6 with 125 reports a second and 0 refused. The firmware lets the
link come up in sniff, which the Switch 2 insists on, and makes it active once streaming starts, so
the first second after a connection still shows `sniff 15.0 ms`.)

## 5. Gyro scaling check

Use a motion-aim game or the Switch 2 controller test screen. Put the Scuf flat, then turn it
exactly 90 degrees around the vertical axis (use a table edge or a book corner as a guide) at a
steady speed, a few times. Do the same slowly and quickly.

1. Run with the default `gyro=2`. Does the on-screen turn match 90 degrees? If the pointer/camera
   turns too far or not far enough, try the other modes:

```powershell
HL --port COM5 --set gyro=1 --seconds 3
HL --port COM5 --set gyro=0 --seconds 3
```

2. Repeat the 90-degree turns for each mode, keep the one that matches best at both speeds, then
   start the bridge normally with it.

The modes differ in how the ESP32 corrects for the time between its Bluetooth reports (see
[`PROTOCOL.md`](PROTOCOL.md) key 0x03). Which one is right depends on how the Switch integrates the three samples
per report, which is only knowable on real hardware. If none of the three matches, note the
on-screen angle for a true 90-degree turn in the table; the ratio tells which scale factor is off.

## 6. Optional: end-to-end check with a phone camera at 240 fps

1. Set the phone to 240 fps slow motion. Frame the Scuf's button (finger visible) and the Switch
   screen in the same shot. Pick a game or menu where one button gives an immediate visible change
   (opening a menu, a jump).
2. Press the button 20 times, a second or more apart, at a steady, quick press. Film it all.
3. Step through the video frame by frame. For each press count the frames from the first frame
   where the button visibly moves down to the first frame where the screen reacts.
4. Average the 20 counts. Convert: **ms = frames x 1000 / 240 = frames x 4.17**. One frame is the
   measurement error, so 20 presses are needed (average error about 4 ms / sqrt(20)).
5. If you have a native controller (a Pro Controller, wired or wireless) do the same 20 presses with
   it and compare the two averages. The difference is the cost of the bridge; the absolute number
   includes the game, the console and the TV, which you cannot change.

This is the only end-to-end measurement. The bridge's `est` stops where the report is handed to the
Bluetooth stack and leaves out the Bluetooth controller queue, sniff waits, air time and Switch
processing, so it is a lower bound. For the same session the camera number minus a native
controller's number should be at least: Scuf to dongle (4.4 ms) + `est`. The rest of the
difference is that missing Bluetooth and Switch time; the display and game parts cancel in the
subtraction.

## Results table

Fill one row per run. `eff gap` = the highest effective gap in the summary (`gap=8 (eff 32!)` -> 32;
the plain gap if the summary shows no `(eff N!)`). `refused` = refused total over the run,
`drops` = link drops seen. `est` is the lower bound described above, not an end-to-end delay.

| # | gap | eff gap | mode | gyro | sniff | pad/s | pc avg ms | rtt avg ms | esp wait avg ms | esp enqueue avg ms | sniff ms | refused | drops | est ms | notes |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 (defaults, 60 s) | 8 | | 1 | 2 | 1 | | | | | | | | | | |
| 2 | 15 | | 1 | 2 | 1 | | | | | | | | | | |
| 3 | 12 | | 1 | 2 | 1 | | | | | | | | | | |
| 4 | 10 | | 1 | 2 | 1 | | | | | | | | | | |
| 5 | 8 | | 1 | 2 | 1 | | | | | | | | | | |
| 6 | 6 | | 1 | 2 | 1 | | | | | | | | | | |
| 7 | 4 | | 1 | 2 | 1 | | | | | | | | | | |
| 8 (sniff off, chosen gap) | | | 1 | 2 | 0 | | | | | | | | | | |
| 9 (sniff off, next lower gap) | | | 1 | 2 | 0 | | | | | | | | | | |

Chosen settings: gap = ____  mode = ____  gyro = ____  sniff = ____

Gyro check (true 90 degree turn):

| gyro | on-screen turn at slow speed | on-screen turn at fast speed | verdict |
|---|---|---|---|
| 2 | | | |
| 1 | | | |
| 0 | | | |

Camera check (optional): frames per press (20 presses) and average:

| Controller | average frames | ms (frames x 4.17) |
|---|---|---|
| Scuf via bridge | | |
| Native controller | | |
| Difference | | |

## App vs Python (measured, dev PC, 2026-12-01)

The Procon Bridge app ([`../app/`](../app/README.md)) against the Python bridge it replaced (removed in 0.4) on the same PC, the same Scuf Omega
(PS5 mode, 250 Hz) and the same ESP32 on a Switch 2 that was in a game (firmware 0.2.0 defaults: gap 6, mode 1,
gyro 2, `sniff=0`). Every run is 30 s, one program at a time, back to back in one session (Python, headless
default, headless `--priority tc`, repeated), `headless` being the app's bridge core with the same per-second
lines. Values are the summary line of each run; the first second of a run (the rate is still settling) is in the
averages. The Python bridge's 30 s run ended in an access violation (exit code `0xC0000005`) after the last
per-second line, before the summary, in 3 of its 6 runs here; the rows marked `*` are the average of the 29
per-second lines from the second second on, so they have no p99.

| Run | pc avg ms | pc p99 ms | pc max ms | rtt avg ms | rtt p99 ms | esp rep/s | refused | esp wait ms | enqueue ms | est ms |
|---|---|---|---|---|---|---|---|---|---|---|
| Python 1 | 0.058 | 0.127 | 0.309 | 1.17 | 1.29 | 123 | 0 | 0.38 | 2.06 | 3.08 |
| Python 2 (`-X faulthandler`) | 0.058 | 0.126 | 0.322 | 1.17 | 1.31 | 123 | 0 | 0.34 | 2.06 | 3.04 |
| Python 3 `*` | 0.058 | | 0.411 | 1.18 | | 125 | 0 | 0.33 | 2.07 | 3.04 |
| Python 4 `*` | 0.059 | | 0.518 | 1.17 | | 125 | 0 | 0.35 | 2.07 | 3.07 |
| Python 5 `*` | 0.058 | | 0.329 | 1.18 | | 125 | 0 | 0.32 | 2.07 | 3.04 |
| headless, default (MMCSS) 1 | 0.018 | 0.039 | 0.200 | 1.16 | 1.32 | 125 | 0 | 0.12 | 2.08 | 2.79 |
| headless, default (MMCSS) 2 | 0.018 | 0.039 | 0.147 | 1.17 | 1.31 | 124 | 0 | 0.12 | 2.07 | 2.79 |
| headless, default (MMCSS) 3 | 0.017 | 0.038 | 0.206 | 1.16 | 1.27 | 125 | 0 | 0.12 | 2.07 | 2.78 |
| headless, `--priority tc` 1 | 0.018 | 0.041 | 0.241 | 1.15 | 1.25 | 124 | 0 | 0.14 | 2.07 | 2.81 |
| headless, `--priority tc` 2 | 0.018 | 0.040 | 0.225 | 1.16 | 1.28 | 125 | 0 | 0.11 | 2.07 | 2.78 |
| release app, window shown, 125 s | 0.016 | 0.038 | 0.181 | 1.16 | 1.30 | 121 (1) | 0 | 0.15 | 2.04 | 2.78 |

(1) The 125 s of the app include a Switch link drop and its automatic reconnection (see the record in
[RELEASE.md](RELEASE.md)); the steady seconds are at 125.

Reading:

- **PC time:** the app is 3.2 times lower than Python on average (0.018 against 0.058 ms), p99 0.039 against
  0.127 ms, and its worst single report is 0.15 to 0.24 ms against 0.31 to 0.52 ms. The design target (avg
  0.03, p99 0.06, max 0.20 ms) is met for the average and the p99; the max is at the limit (0.147, 0.200, 0.206
  with the default priority; one extreme sample per run).
- **RTT:** 1.15 to 1.17 ms for the app, 1.17 to 1.18 ms for Python: the same, within the 0.05 ms the design allows.
- **ESP32 side:** the same 125 reports a second, 0 refused, sniff 0.0 ms in every run. The ESP32's input wait
  (INPUT arrival to send call) is 0.12 ms with the app against 0.33 to 0.38 ms with Python, so the app's
  frames land at a better phase of the gap. `est` is 2.78 to 2.79 ms for the app against 3.04 to 3.08 ms for
  Python: the whole gain is the PC time and the wait; Bluetooth enqueue (about 2.07 ms) is firmware and link.
- **Priority:** MMCSS (`mmcss-games-high`) and `TIME_CRITICAL` give the same PC time (0.018 ms), the same
  RTT and the same `est` within 0.03 ms; TIME_CRITICAL's max and p99 were a little higher (0.225 to 0.241 ms and
  0.040 to 0.041 ms against 0.147 to 0.206 and 0.038 to 0.039), a difference of the size of the run-to-run
  spread. No clear winner, so `sys::DEFAULT_PRIORITY` stays on MMCSS. Not tried: a CPU-loaded PC (the design's
  WP10 asks for it with a game benchmark; this session had the idle PC and the Switch in a game, not the PC).

## If something goes wrong

- `rtt n/a`: the ESP32 does not answer PING. Wrong port, firmware not running, or an old
  firmware without PING/CONFIG. `--set` then reports `0 cfg replies`.
- `esp no STATS`: the Switch link is not up; STATS are only sent while connected.
- `pc max` jumps above 1 ms now and then: another program is using the CPU. Close it, or check
  that the first output line says `process HIGH, input thread TIME_CRITICAL`.
- Serial write errors: try another USB port or a shorter cable. `WRITE FAILS n` is the same
  problem showing up as zero or short writes instead of an error.
- `gap=8 (eff 32!)`: the firmware raised the gap because the Bluetooth link was congested. Use a
  larger configured gap; a smaller one cannot be carried.
- The gyro reads 0 while the Scuf is off or out of range: that is intended. The PC sends gyro 0
  (and the last accel) when the pad's sensor stops updating for about 20 ms, so the Switch's
  camera does not keep turning.
- `warning: STATS frame of 24 bytes ignored`: the firmware is older than this PC app; reflash it.
- To go back to the defaults at any time: `HL --port COM5 --set reset --seconds 3`, or Settings > Reset ESP32 to its defaults in the app.
