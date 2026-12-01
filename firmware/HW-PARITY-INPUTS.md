# What to watch on hardware: inputs for the parity session (WP15 baseline on C, WP16 on Rust)

The checklist itself (H01-H24, pass criteria) is `docs/V2-DESIGN.md` 3.12.4. This file says, per item, **what the
Rust platform layer can get wrong and which log line, number or timing shows it**. It builds on the notes of the
bridge core (`app/crates/procon-fw-core/src/bridge/README.md`, design risk K6). The decisions are the core's and
are simulated (S01-S15); what is *not* proven before the first run is everything that touches the real stack:
the C callbacks, the task wake-ups, the timer, the critical section, NVS, the UART.

Read the numbers against the **C baseline of the same session** (WP15), never against the design's figures.

## Setup that matters for every item

- Two images: the normal one (H01-H08, H11-H16, H19) and the debug-log one (H09, H10, H17, H20). The debug build
  has the same behaviour plus the trace, the commands `0x70..0x77` and the `stack hw` / `hot allocs` lines.
- The boot line says `procon-bridge 0.4.0 boot, reset reason N`; INFO says implementation Rust, board
  `esp32-devkit`. A `reset reason 3` (software) after a watchdog restart is expected, `reset reason 1` (power-on),
  `4` (panic) or `5/6` (watchdog) after a run is **not**. A panic prints `panic: <file>:<line>` first (best effort:
  it needs the TX lock free).
- Do not flash with a NVS erase: H02 depends on the C pairing and `bdaddr`.
- STATS (PROTOCOL.md 0x23), the numbers to quote for every speed item: accepted, refused, INPUT frames, wait
  avg/max, enqueue avg/max (offsets 6, 8, 10, 12), sniff interval, effective gap. Three consecutive lines each.

## H03 Discoverability

After the app's Pair (COMMAND 0x01) the log must read, in order:

1. `command: forget host`, `forget: host cleared`, then STATUS 1 within about a second of the unplug
   (`forget: unplug failed, restarting` = the VC unplug did not complete: `esp_bt_hid_device_virtual_cable_unplug`
   or its event is wrong, and the firmware restarts into pairing, which still works but is the thing to report).
2. `pairing: discoverable as 'Pro Controller' (open Change Grip/Order on the Switch)`.
3. 500 ms later, from the manager: `class of device 0x002508 (want 0x002508)`, `bd addr XX:..`,
   `btm: disc 2 inq W/I conn 1 page W/I cod 0x00....`, then four `hci 0x.... status 0x00: ..` lines 40 ms apart:
   `0C19: 03`, `0C38: 01`, `0C39: 01 33 8B 9E`, `0C23: 08 25 00`.

Rust-specific:

- `class of device` is read through the bindgen bit-field accessors of `esp_bt_cod_t` (`gap_get_cod`) and written
  with its setters (`gap_set_cod`). If it prints `0x000508` the limited bit is missing (the enforcer should then log
  `cod 0x000508 -> 0x002508 (rc 0x0)` once, 150 ms later cycle the scan, and the next `class of device` read 0x002508).
  If it prints a number with the right bits in the wrong place (`0x000A04`, `0x080500`...) the bit-field layout
  assumption is wrong: stop, it is a one-line fix in `ffi::gap_get_cod` / `gap_set_cod`.
- `btm: disc` must be `2` (general). `1` = limited: the ESP32 controller then answers no inquiry.
- The `hci` answers arrive in the small `hciT` task, which only queues them; the manager prints them (same text,
  same order, up to 200 ms later than the C firmware printed them) through the TX mutex: the four lines must be
  whole (no interleaving with a STATUS). A missing line = `hci_command` failed (`hci probe 0x.... not sent`).
- `set_scan_mode(general discoverable) failed 0x..` must not appear.
- The `tools/bt_inquiry.py --find "Pro Controller"` exit code 0 with CoD 0x002508 is the ground truth.

## H05 Re-auth race regression (10 reconnections)

What is new in Rust: the two halves of the fix still run in C (`shim_install_auth_complete_hook`, and
`shim_mark_peer_authenticated` from the GAP `ACL_CONN_CMPL` callback), but the second now goes
`gap_cb` (ffi.rs) → `gap::on_event` → `Bridge::on_gap_event` → `StackQuirks::mark_peer_authenticated`.

- Boot: `auth-complete hook installed` must be there. `NOT installed (BTM callback missing)` = the hook ran too
  early (before `esp_bluedroid_enable` returned) or BTM is not what the shim expects: H04 will fail with `0x113`.
- Each reconnect (ESP32 reset ×5, `procon_input --command 77@5` ×5): `reconnect to stored host XX:..` (reset case),
  STATUS 2, `connected to XX:..`, STATUS 3, then 4 within the usual time.
- The regression signature is `acl disconnected, reason 0x113` (the Switch dropped us: Bluedroid reports
  `0x100 | HCI reason 0x13`, and the LOG prints the whole value as the C firmware does) within 10 s of
  `connected to`, followed by `connect failed` / STATUS 2 loops. After a `0x77` **our own** drop is expected and
  should read `reason 0x116` (local host terminated, `0x100 | 0x16`; confirm this on the C baseline), that one is
  not a failure.
- `hid: stale congested flag cleared at connect` may appear; it is the F58 fix working, not an error.
- Fail-fast tell: STATUS 4 reached but `accepted` stays 0 and `watchdog: link stuck, repair: ...` fires: that is
  H09's territory, not the re-auth race.

## H06 / H16 / K6 Streaming numbers, PING RTT, the global critical section

Pass: accepted 124-126/s, refused 0, effective gap 6, sniff interval 0 after `handshake done`; wait avg, enqueue
avg and PING RTT mean within 10 % of the C figures or better.

K6 is the one the design names as the likely timing difference: every shared structure of the bridge sits behind the
**one global lock**, the `critical-section` of `platform/espidf/critical.rs`: an IDF spinlock with interrupts masked
(the C firmware's `portENTER_CRITICAL`; a section must never block and only copies). esp-idf-hal's own implementation,
a recursive FreeRTOS mutex, was measured in WP16 and cost about 100 us of wait per report (PARITY.md section 11), so it is not used.
Longest holder: the 48-byte report build. Watch:

- **wait avg / max** (offsets 6, 8) and **enqueue avg / max** (10, 12): the first moves if the send task waits for a
  section held by the BTC task (core 0) or the RX task; a rising *max* with a flat *avg* is the lock.
- **RTT**: the PONG is built under the TX mutex, not the critical section, so RTT moving means the RX task is
  late (priority 6 under `bt_send` 8, or ISR latency).
- If a number is worse than +10 %: first try `opt-level = 3` for `procon-fw-core` (design 3.7 rule 8), then the
  per-structure locks of K6. Record which one fixed it.
- Compare at the same gap and mode, 60 s each, the C and Rust runs back to back.
- Release is `opt-level = "s"` with fat LTO for the Rust code; the IDF's C code is `-Og` in both builds
  (`[profile.release.package.esp-idf-sys] opt-level = 1` gives `CONFIG_COMPILER_OPTIMIZATION_DEBUG`, as the C
  firmware has). Rust should win on `enqueue`, which is mostly C stack time either way.

## H08 Sniff

- `sniff=1` (CONFIG 0x04 = 1): `cfg 0x04=1`, then STATS sniff interval 24 and about 65 reports/s;
  `link mode: N sniff entries (+d), now sniff 24 slots (15.00 ms)` once a second while it changes.
- `sniff=0`: after `handshake done` a line `sniff cleared in the link policy on this link (key 0x04 = 0)`, STATS sniff
  interval 0. If the Switch forces sniff anyway you see `link mode: ..., ... the Switch forced it` and
  `sniff N slots although refused: clearing the link policy again (try K)` with `pm: acl 0x.. state 0x.. interval N,
  power command pending on 0x..`; it must resolve within 2 tries.
- Rust-specific: the policy change runs in the BTC task through `shim_run` (`QuirkOp::ApplyPolicy` /
  `EnforceSniff`). Never expected: `sniff policy change not queued`, `exit sniff command not sent`.
- Toggle 0 → 1 → 0 live: each change must show the `sniff allowed again` / `cleared` line (BTC task) without a drop.

## H09 / H10 Watchdog and congested-flag fixes (debug build)

- `0x75`: `debug: setting the HID congested flag`, then within about 1.5 s
  `watchdog: link stuck, repair: HID congested flag was set, cleared, power manager looked fine ...`, then
  `watchdog: hid layer: flags 0x2? ...` (bit 0x20 = congested, read before the clear) and `watchdog: l2cap: ...`;
  streaming resumes within 2 s, STATUS stays 4, no drop.
- `0x74` (persistent fake, 40 s): repair line at 1.5 s, then
  `watchdog: no report accepted for 2500 ms, dropping the link (1)`, the drop and reconnect, and on the second strike
  without streaming in between `watchdog: link stuck again, restarting the firmware`; before it a neutral RUMBLE
  reaches the app, 100 ms later the chip restarts: next boot line `reset reason 3`.
- H10: `0x76` toggles `debug: stale-flag fixes OFF` / `on`. With the fixes on, five `0x77` in a row give five clean
  reconnects (STATUS 4, no `connect failed (status 3)`; BUSY = the HID flag reset did not run before the connect).
- Rust-specific: `ResetHidFlags` is posted with `shim_run` *before* `esp_bt_hid_device_connect`; both go through the
  BTC queue in that order. If the stuck reconnects are back, look at that order first. The repair runs in the BTC
  task and formats three long lines there: BTC stack (6144; 8192 in the debug build, which this test uses) is the place a stack overflow would show (reset reason 4
  with `panic:` or a silent reboot at the repair).

## H11 Sleep / wake

- Switch sleeps: `sub 0x06`, `Switch asked to disconnect`, `acl disconnected, reason 0x..`,
  `disconnected, Switch asleep: idle until a button is pressed`, STATUS 0. For 60 s: no STATUS 2, no
  `connect failed`, no paging.
- A button (not the 0x40/0x80 bits of the shared byte): `button pressed while idle: reconnecting` within about
  200 ms of the press, STATUS 2, then 3 and 4. Rust-specific: the wake goes RX task → `Bridge::on_input` →
  `wake_mgr` (`MGR_WAKE` notification) → manager; a late wake (up to 200 ms) is the periodic poll, a missing one
  means the notification is not reaching `bt_mgr`.
- No answer from the Switch: `no reconnect after 30 s: idle until a button is pressed` at 30 s (+/- 200 ms), STATUS 0.
- The Switch may also page us while idle (connectable): STATUS 0 → 3 directly, no `button pressed` line.

## H17 Long run and resources (debug build, 30 min)

- No `watchdog:`, no `acl disconnected`, no boot line, no `panic:`.
- `stack hw:` lines come 10 s into streaming, then every 60 s, in two lines:
  `stack hw: link_rx N bt_send N bt_mgr N bt_status N dbg_log N` and `stack hw: BTC_TASK N BTU_TASK N hciT N esp_timer N main N`.
  N is the **least free stack ever**, bytes. Pass is every N above 1024 (`hciT` has only 2560 in all: it runs the
  HCI callback, which just queues the answer, so it should stay far above; a `-` means the name was not found).
  Likeliest to be low: `BTC_TASK` (8192 in this build; its `core::fmt` lines of the watchdog and the callbacks, and
  the trace), `bt_status` (4096), `esp_timer` (3584, runs our timer callback). Any N below 1024: raise that stack (`app.rs` table; BTC via `sdkconfig.defaults`).
- `hot allocs: T (+d ...)`: T counts allocations made on `link_rx`, `bt_send` and the BTC task since boot. T is a
  small constant at the first report (a lazily allocated mutex of the first use); **d must be 0 at every later
  report**. A growing d: find the allocation (formatting into a `String`, a `Box`, a channel); the hot paths must
  allocate nothing.
- The same line carries `heap ... free, ... min` (must not trend down: no leak) and `intr data cut` (must stay 0:
  an output report longer than 64 bytes).

## H19 UART health / H20 Debug trace

- H19, 5 min at 250 Hz: no `link: dropped N bad-crc M bad-header K stalled in 5s` after the first seconds. The
  Rust differences are the UART driver (installed on the RX task on core 1, thresholds 16 / 2 symbols set through
  raw calls) and the critical section: a *burst* of dropped frames that lines up with sends is K6 (the section
  holds the UART interrupt off on core 1 while a report is built); a steady trickle is the driver settings.
  PONG must still go out before the INPUT wake-up (RTT, H16).
- H20 (debug build): `I (ms) BT_*` trace lines at boot and during connection set-up; they **stop 2.4 s into
  streaming** and **resume on a drop and on a watchdog repair**. The firmware's own lines carry `I (ms) app: `, so
  they interleave in time order. `dbg: N log lines dropped (ring full)` should be rare (a burst at the connect is
  fine, a steady count is not).

## F36 The send wait (timer plus notification)

The wait is an `esp_timer` one-shot for the exact deadline plus a notification wait bounded by
`max(gap, wait) + 20 ms`. The timer is created once in the send task and re-armed (stop, start) on every pass.

- **Healthy**: with gap 6, mode 1: 124-126 accepted/s; wait max in the low hundreds of us.
- **Timer callback lost or timer not created** (the code falls back to the bound alone): the rhythm becomes
  one report per about 26 ms (gap 6 + 20 ms), so **about 38 accepted/s** and a wait avg in the tens of ms.
  That number is the signature; it is not a Bluetooth problem.
- **Lost wake-ups on INPUT**: reports follow the keep-alive (15 ms) instead of the arrival: accepted ~66/s with
  wait avg near 7 ms.
- Timer and notification run on core 0 (`esp_timer` task, priority 22) and wake a core-1 task: the wake adds an
  inter-core notification the C firmware had too; compare `wait avg` with the C baseline at gaps 4, 6 and 8 (H07).

## S13 Connect retries (not forcible on hardware; watch the passive cases)

S13 is a simulation (delays 1.5, 1.5, 3, 3, 3, 5 s; 12 s stuck; 5 BUSY). To see the real thing, switch the Switch
off completely (not sleep) with a stored host and watch the manager page it:

- STATUS 2 stays; `connect failed (status N)` for the first 3 failures, then every 10th only; the spacing between
  attempts follows 1.5, 1.5, 3, 3, 3, then 5 s (use the debug build's `I (ms)` stamps).
- `hid layer stuck busy, restarting` must never appear in a normal run (H18: BUSY has no reliable trigger).
  Several `connect failed (status 3)` in a row after an abrupt drop = the HID flag reset order again (H10).
- A connect that never answers: after 12 s the attempt is counted as failed and retried (no log line of its own;
  the next `connect failed` count shows it).
- After the Switch is switched on again the next attempt must connect without a pairing (bonds intact).

## The first minute on a chip (before the numbers)

In order: boot line and `settings:` (H01); `bt: sleep_disable 0x0, tx power set 0x0 (levels 4..7, +9 dBm is 7)`;
`auth-complete hook installed`; `bd addr` equal to the C value, **without** `(differs from wanted)` (H02: the base MAC
rule, `esp_base_mac_addr_set` with the address minus 2); `reconnect to stored host`; STATUS 2 → 3 → 4 within 15 s.
A missing line points at the step: no `bt:` line = `bluetooth start failed 0x..` came instead (the code names the
step); no `reconnect to stored host`/`pairing:` line = the HID callback chain (INIT, REGISTER_APP) never ran, which
also means the manager, send and status tasks were never started (they start from REGISTER_APP).
