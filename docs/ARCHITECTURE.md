# Architecture

How the pieces fit, where time goes, and where to change what. For the byte-level contract see
[PROTOCOL.md](PROTOCOL.md); for behaviour details see [pc/README.md](../pc/README.md) and
[firmware/README.md](../firmware/README.md). Back to the [project README](../README.md).

> Status: experimental. Timing figures marked *computed* follow from the design (baud rate, frame
> size, configured gap); figures marked *measured* come from a run on a PC without an ESP32. Nothing
> in this document has been measured on a real Switch 2 yet.

## Components

| Component | Where | Language | Job |
|---|---|---|---|
| PC bridge | `pc/` | Python 3.12 | Read the controller over HID, convert to Pro Controller values, write INPUT frames to the serial port, print ESP32 status, send runtime settings, measure latency |
| ESP32 firmware | `firmware/` | C, ESP-IDF 5.5 via PlatformIO | Pair with the Switch over Bluetooth Classic as a Pro Controller, answer its handshake, send 0x30 input reports built from the INPUT frames, report state and statistics back |
| Serial contract | `docs/PROTOCOL.md` | | The only thing the two halves share. Changing it means changing both |

## Data flow

```mermaid
flowchart LR
    pad["Controller<br/>(HID, 250 Hz)"] -->|HID report| hid["PadSource<br/>hid.read, blocking"]
    hid --> parse["parsers.py<br/>DualSense / DS4"]
    parse --> conv["convert.py<br/>buttons, sticks, IMU"]
    conv --> enc["protocol.py<br/>INPUT frame, CRC-8"]
    enc -->|"USB serial 921600 8N1"| rx["link.c<br/>RX task"]
    rx --> parser["frame_parser.c"]
    parser --> store["bt_hid.c<br/>store + timestamp"]
    store --> send["send task<br/>pace.c, pro_report.c"]
    send -->|"0x30 report"| bt["Bluedroid HID device"]
    bt -->|"Bluetooth Classic"| sw["Switch 2"]
    sw -->|"output reports 0x01 / 0x10"| bt
    bt --> rumble["RUMBLE / STATUS / LOG / STATS"]
    rumble -->|serial| pcrx["bridge.py<br/>serial-rx thread"]
```

Forward path, per controller report:

1. The controller report arrives (USB, 4 ms apart for a Scuf Omega in PS5 mode). The input thread is
   blocked in `hid.read(n, 8 ms)` and wakes when the report lands. No polling, no sleep.
2. `parsers.py` extracts buttons, sticks and IMU from the DualSense or DS4 layout, with the pad's
   factory calibration when it serves one.
3. `convert.py` maps buttons, converts sticks to 12 bits, swaps and rotates IMU axes into Switch
   units and builds a 3-sample IMU window ending at the newest sample.
4. `protocol.py` encodes the 45-byte INPUT payload into a 50-byte frame and `bridge.py` writes it
   to the serial port at once (a PING may go in the same write when measuring latency).
5. On the ESP32 `link.c` reads the bytes in the RX task, `frame_parser.c` resyncs on `A5 5A` and checks
   the CRC, and `bt_hid_on_input` stores the INPUT with a time stamp.
6. The send task (`bt_hid.c`, timing decisions in `pace.c`) decides when the next 0x30 report goes
   out. `pro_report.c` builds it (timer, battery, buttons, sticks, vibrator byte, IMU with the gyro
   scaled by the real time since the last report).
7. `esp_bt_hid_device_send_report` hands it to the Bluedroid stack, which sends it over the Bluetooth
   Classic HID interrupt channel.

Return path: the Switch sends output reports (handshake subcommands, rumble, player lights). The
firmware answers subcommands itself from the virtual SPI flash in `spi_image.c`, forwards rumble
bytes to the PC as `RUMBLE` frames, and reports its state as `STATUS` (once a second and on change),
`STATS` (once a second while connected) and `LOG` frames. The PC turns `RUMBLE` into a DualSense
or DS4 output report when the controller has motors.

## Threads and tasks

### PC (`pc/`)

| Thread | Where | Role |
|---|---|---|
| Input (main) thread | `Bridge._pump`, `PadSource` in `bridge.py` | Blocking HID read, parse, convert, encode, serial write. On Windows: process HIGH priority, thread TIME_CRITICAL, 1 ms timer resolution, GIL switch interval 0.5 ms |
| `serial-rx` | `SerialLink._rx_loop` in `bridge.py` | Reads STATUS, LOG, STATS, PONG and RUMBLE frames. Priority HIGHEST so a PONG is time-stamped promptly. Never delays the input thread |
| Latency reporter | `LatencyReporter` in `latency.py` | Only with `--latency`: prints one line per second. The input thread only appends two numbers per report |

All timing uses `time.perf_counter()` (`time.monotonic()` ticks every 15.6 ms on Windows).

### ESP32 (`firmware/`)

| Task | Core | Priority | Role |
|---|---|---|---|
| `link_rx` (`link.c`) | 1 | 6 | Reads the UART, parses frames, answers PING at once, stores INPUT, applies COMMAND and CONFIG |
| `bt_send` (`bt_hid.c`) | 1 | 8 | Wakes on a new INPUT or an `esp_timer` deadline, asks `pace.c` whether to send, builds and sends the 0x30 report. Higher than `link_rx`, so it preempts it |
| `bt_mgr` (`bt_hid.c`) | 1 | 4 | Pairing, reconnect, NVS writes, anything that may block |
| `bt_status` (`bt_hid.c`) | 1 | 3 | STATUS and STATS once a second |
| Bluedroid BTC / BTU, Bluetooth controller, `esp_timer` | 0 | 18 / 19 / IDF | Radio and host stack, kept away from the UART and send path |

Cross-task state is a set of atomic 32-bit settings (`settings.c`) and one stored INPUT frame.
`bt_btc.c` is the only file built with the Bluetooth component's private includes; it runs code in
the BTC task to change the link policy (sniff) of the live connection.

## Timing budget

One state change, from a button press to the Switch, passes these stages:

| Stage | Time | Basis |
|---|---|---|
| Controller to its USB receiver | about 4.4 ms for a Scuf Omega | third-party figure (gamepadla); not part of this project |
| Wait for the next HID report | 0 to 4 ms (250 Hz) | design; 247 reports/s *measured* |
| PC parse, convert, encode, write | 0.03 ms average, 0.16 ms max | *measured* with `--no-serial`, so without the real `WriteFile` call |
| Serial transfer of one 50-byte INPUT frame | 0.54 ms | *computed*: 50 bytes x 10 bits at 921600 baud |
| ESP32 receive and hand-off to the send task | tens of microseconds | design: FIFO threshold 16 bytes, RX timeout 2 symbols (about 22 us) |
| Wait in the ESP32 for the report gap | 0 to gap; 4 ms average at the default 8 ms gap | *computed*; about 0.35 ms average age of the carried INPUT with arrival alignment in the host simulation (`test_pace.c`) |
| Enqueue into the Bluetooth stack | unknown | reported in STATS (offsets 10 and 12); needs hardware |
| Bluetooth controller queue, sniff wait, air time | unknown | needs hardware |
| Switch processing | unknown | not controllable |

The `est` figure printed by `--latency` adds the PC time, half the serial round trip and the ESP32
wait and enqueue times. It is a lower bound that stops where the Bluetooth stack takes over. The
end-to-end number comes only from the camera test in [LATENCY.md](LATENCY.md).

The main levers, all at run time (`--set`, see [PROTOCOL.md](PROTOCOL.md) key 0x01 to 0x04): the
minimum gap between 0x30 reports (`gap`), send on arrival versus fixed cadence (`mode`), gyro
scaling for the shorter report interval (`gyro`), and whether sniff mode is allowed (`sniff`).
The firmware backs the gap off by itself when the stack refuses reports (congestion).

## Where to change what

| I want to change... | Look at |
|---|---|
| Support another controller or report layout | `pc/parsers.py` (parsing, calibration), `pc/bridge.py` (VID:PID table, `--format`), tests in `pc/tests/` |
| Button mapping, stick or IMU conversion | `pc/convert.py`, `pc/tests/test_convert.py` |
| Serial frame format, a new frame type or config key | `docs/PROTOCOL.md` **first**, then `pc/protocol.py` and `firmware/src/protocol.h`, `frame_parser.c`, `bt_hid.c` / `rt_config.c` / `settings.c`; both sides and both test suites in the same PR |
| Command line options, reconnect logic, priorities | `pc/bridge.py` |
| `--latency` numbers | `pc/latency.py`, STATS fields in `firmware/src/bridge_stats.c` |
| When and how fast Bluetooth reports are sent | `firmware/src/pace.c` (pure logic, host-tested), `bt_hid.c` (send task), defaults in `config.h` |
| Content of a 0x30 / 0x21 report, subcommand replies | `firmware/src/pro_report.c` |
| What the Switch reads from the "controller" (colors, calibration, serial) | `firmware/src/spi_image.c` |
| Pairing, reconnect, sleep handling, SDP / Class of Device | `firmware/src/bt_hid.c` |
| Sniff mode / link policy | `firmware/src/bt_btc.c`, `bt_hid.c` |
| UART driver, RX task | `firmware/src/link.c` |
| Build settings, Bluetooth stack options | `firmware/sdkconfig.defaults`, `firmware/platformio.ini`, `firmware/src/config.h` |
| CI | `.github/workflows/ci.yml` |

Pure-C modules (`crc8`, `frame_parser`, `spi_image`, `pro_report`, `rt_config`, `pace`,
`bridge_stats`) are unit tested on the host with `pio test -e native`. `bt_hid.c`, `bt_btc.c`,
`link.c` and `settings.c` need ESP-IDF: they are only build-checked in CI. Keep logic in the pure
modules when you can, so it stays testable.
