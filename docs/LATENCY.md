# Latency test plan (hardware)

Part of [esp32-procon-bridge](../README.md). Results from this plan are the most useful
contribution right now: post them with the
[hardware test report](https://github.com/NoxLoveYa/esp32-procon-bridge/issues/new?template=hardware_test_report.yml)
issue form (see [CONTRIBUTING](../CONTRIBUTING.md)).

Goal: find the lowest-delay ESP32 setting that your Switch 2 link carries without refused
reports or drops, and check the gyro scale. About 30 minutes. You need the Scuf (PS5 mode) with its
receiver on the PC, the flashed ESP32 on USB, and the Switch 2 on a game or the controller test
screen.

Notation: `COM5` is the ESP32's port (`python pc/bridge.py --list` shows it). Run everything
from the project root. Settings are saved on the ESP32, so each `--set` stays until you change
it. Stop a run with Ctrl+C; it still prints the summary.

What the numbers mean (full table in [`pc/README.md`](../pc/README.md)):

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

1. `cd firmware`, then `pio run -t upload` (add `--upload-port COM5` if it does not find the
   board). If it cannot enter the bootloader, hold BOOT, tap EN, release BOOT, retry.
2. Back in the project root: `python pc/bridge.py --port COM5 --pair`. Wait for
   `pairing confirmed`.
3. On the Switch 2 open Controllers > Change Grip/Order. The bridge prints
   `[esp32] state: streaming` once it is connected. See [`firmware/README.md`](../firmware/README.md) if it does not pair.
4. Wake the Scuf (move a stick) and check that the bridge printed
   `controller: 1B1C:3A29 ... layout=dualsense USB`. If `--raw` shows byte-for-byte identical
   reports forever, the pad is off or not linked to its receiver.

Check the serial link is alive: `python pc/bridge.py --port COM5 --set reset --set-only` should print
`[esp32] cfg ...` lines. That also puts the ESP32 back on its defaults before you start.

## 2. Baseline with the defaults, 60 s, while playing

```powershell
python pc/bridge.py --port COM5 --set gap=8 --set mode=1 --set gyro=2 --set sniff=1 --latency --latency-seconds 60
```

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
python pc/bridge.py --port COM5 --set gap=10 --latency --latency-seconds 120
```

Play the whole 2 minutes. A value passes when the summary shows `refused total 0`, no `(eff N!)`
next to the gap (the firmware did not back the gap off) **and** no link drop. Stop at the lowest
passing gap: that is your setting. If a value fails, go back to the last passing one
(`--set gap=<that> --set-only`) and use that.

Do not trust a single quiet second: read the `ref` column and the `gap=` field over the run, and
the `refused total` and the effective gap in the summary. Write the effective gap in the table's
`eff gap` column (the plain gap if it never differed).

## 4. Repeat without sniff mode

Sniff mode lets the Switch slow the Bluetooth link down to save power, which adds delay. Set it
off, then repeat step 3 at your chosen gap and at the next lower one:

```powershell
python pc/bridge.py --port COM5 --set sniff=0 --set gap=8 --latency --latency-seconds 120
```

The firmware applies a `sniff` change at once on the live link when it can. The `sniff` figure in
the esp line must read 0.0 ms (active mode). If STATS still shows a nonzero sniff interval after
`--set sniff=0`, tap EN on the ESP32 to reboot it. It keeps its settings and reconnects to the
Switch, and the bridge resyncs by itself. Compare `est`, the esp wait and enqueue averages and
refused counts with the same gap at `sniff=1`. Keep `sniff=0` only if it is better and stays
stable for 2 minutes; some Switches drop more often in active mode.

## 5. Gyro scaling check

Use a motion-aim game or the Switch 2 controller test screen. Put the Scuf flat, then turn it
exactly 90 degrees around the vertical axis (use a table edge or a book corner as a guide) at a
steady speed, a few times. Do the same slowly and quickly.

1. Run with the default `gyro=2`. Does the on-screen turn match 90 degrees? If the pointer/camera
   turns too far or not far enough, try the other modes:

```powershell
python pc/bridge.py --port COM5 --set gyro=1 --set-only
python pc/bridge.py --port COM5 --set gyro=0 --set-only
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

## If something goes wrong

- `rtt n/a`: the ESP32 does not answer PING. Wrong port, firmware not running, or an old
  firmware without PING/CONFIG. `--set` then reports `0 cfg replies`.
- `esp no STATS`: the Switch link is not up; STATS are only sent while connected.
- `pc max` jumps above 1 ms now and then: another program is using the CPU. Close it, or check
  that the first output line says `process HIGH, input thread TIME_CRITICAL`.
- Serial write errors: add `--write-timeout 0.01` to the command. `WRITE FAILS n` is the same
  problem showing up as zero or short writes instead of an exception.
- `gap=8 (eff 32!)`: the firmware raised the gap because the Bluetooth link was congested. Use a
  larger configured gap; a smaller one cannot be carried.
- The gyro reads 0 while the Scuf is off or out of range: that is intended. The PC sends gyro 0
  (and the last accel) when the pad's sensor stops updating for about 20 ms, so the Switch's
  camera does not keep turning.
- `warning: STATS frame of 24 bytes ignored`: the firmware is older than this PC app; reflash it.
- To go back to the defaults at any time: `python pc/bridge.py --port COM5 --set reset --set-only`.
