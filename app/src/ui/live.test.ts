import assert from "node:assert/strict";
import type { BridgeState, LatencySecond, LiveFrame } from "../api";
import { bandOf, chainOf, latencyParts, padName, summaryLine, touchHeading, touchReadout } from "./live";
import { STANDBY } from "./phase";

const DUALSENSE = { name: "DualSense Wireless Controller", vid: 0x054c, pid: 0x0ce6, layout: "dualsense" as const, bus: "usb" as const, calibration: "device" as const, rumble: true };
const state = (over: Partial<BridgeState> = {}): BridgeState => ({
  running: true,
  phase: "streaming",
  priority: null,
  controller: DUALSENSE,
  controller_hint: null,
  esp: { port: "COM5", chip: "esp32", status: { state: 4, leds: 1 }, firmware: "0.4.0", firmware_outdated: false, info: null, protocol: 2 },
  link_problem: null,
  pairing: { step: "idle", message: null },
  config: [],
  eff_gap_ms: null,
  candidates: { pads: [], ports: [{ name: "COM5", vid: 0x10c4, pid: 0xea60, description: "CP210x", serial: null }] },
  error: null,
  board: null,
  detect: { status: "idle", message: null, facts: null, candidates: [] },
  ...over,
});
const esp = (status: { state: 0 | 1 | 2 | 3 | 4; leds: number } | null, over: Partial<NonNullable<BridgeState["esp"]>> = {}): BridgeState["esp"] => ({
  port: "COM5",
  chip: "esp32",
  status,
  firmware: "0.4.0",
  firmware_outdated: false,
  info: null,
  protocol: 2,
  ...over,
});

// --- names ---------------------------------------------------------------------------------------------------------------------------------
assert.equal(padName(DUALSENSE), "DualSense");
assert.equal(padName({ ...DUALSENSE, layout: "ds4", pid: 0x09cc }), "DualShock 4");
assert.equal(padName({ ...DUALSENSE, vid: 0x1b1c, pid: 0x3a29 }), "SCUF Omega");
assert.equal(summaryLine(state()), "DualSense → Switch");
assert.equal(summaryLine(state({ controller: null })), "No controller → Switch");
assert.equal(summaryLine(null), "No controller → Switch", "before the first state");

// --- the band: streaming ---------------------------------------------------------------------------------------------------------------------
{
  const b = bandOf(state(), 250);
  assert.deepEqual([b.title, b.sub, b.tone, b.playing, b.leds], ["Playing on the Switch", "everything is connected", "ok", true, 1]);
  assert.equal(b.action?.kind, "stop");
  assert.deepEqual(b.chain.map((n) => [n.key, n.title, n.line1, n.state]), [
    ["pad", "DualSense", "USB · 250 Hz", "ok"],
    ["esp", "ESP32 board", "COM5 · ready", "ok"],
    ["switch", "Switch", "Connected", "ok"],
  ]);
  assert.equal(b.chain[1].line2, "Firmware 0.4.0");
  assert.equal(b.chain[2].line2, "Player 1");
  assert.equal(bandOf(state(), null).chain[0].line1, "USB", "no pad rate yet: no number");
}

// --- standby: the new text of phase.ts ------------------------------------------------------------------------------------------------------------
{
  const b = bandOf(state({ phase: "ready", controller: null, controller_hint: "The SCUF receiver is in PC mode: switch it to PS5 mode for gyro.", esp: esp({ state: 0, leds: 0 }) }), null);
  assert.equal(b.title, STANDBY, "the band says the standby sentence");
  assert.equal(b.title, "Standby: connect a controller to show up on the Switch");
  assert.equal(b.tone, "neutral", "standby is not a warning");
  assert.equal(b.playing, false);
  assert.deepEqual(b.chain.map((n) => n.state), ["off", "ok", "off"], "no controller: dim; the board is ready; the Switch does not see it");
  assert.deepEqual([b.chain[0].title, b.chain[0].line1, b.chain[0].line2], ["No controller", "Not found", "Standing by"]);
  assert.deepEqual([b.chain[2].line1, b.chain[2].line2], ["Standby", "Hidden for now"]);
  assert.match(b.chain[0].detail, /PC mode/, "the receiver hint is the tooltip");
  assert.equal(b.sub, "The SCUF receiver is in PC mode: switch it to PS5 mode for gyro.", "and the line under the headline");
}

// --- the chain in each state -----------------------------------------------------------------------------------------------------------------------
const stateOf = (over: Partial<BridgeState>) => chainOf(state(over), 250).map((n) => `${n.state}:${n.line1}`);
assert.deepEqual(stateOf({ running: false, phase: "stopped", controller: null, esp: null }), ["off:Bridge off", "off:Bridge off", "off:Bridge off"], "stopped");
assert.deepEqual(stateOf({ phase: "ready", esp: esp({ state: 0, leds: 0 }) }), ["ok:USB · 250 Hz", "ok:COM5 · ready", "off:Not connected"], "idle: a button reconnects");
assert.deepEqual(stateOf({ phase: "ready", esp: esp({ state: 1, leds: 0 }) }), ["ok:USB · 250 Hz", "ok:COM5 · ready", "busy:Ready to pair"], "discoverable");
assert.deepEqual(stateOf({ phase: "ready", esp: esp({ state: 2, leds: 0 }) }), ["ok:USB · 250 Hz", "ok:COM5 · ready", "busy:Connecting…"]);
assert.deepEqual(stateOf({ phase: "ready", esp: esp({ state: 3, leds: 0 }) }), ["ok:USB · 250 Hz", "ok:COM5 · ready", "busy:Connecting…"], "the handshake folds into connecting");
assert.deepEqual(stateOf({ phase: "searching", esp: null, link_problem: null, candidates: { pads: [], ports: [] } }), ["ok:USB · 250 Hz", "warn:Not found", "off:No link"], "no board plugged in");
assert.deepEqual(stateOf({ esp: null, link_problem: { kind: "port-busy", message: "" } }).slice(1, 2), ["warn:COM5 in use"], "port busy");
assert.deepEqual(stateOf({ phase: "link-open", esp: null, link_problem: { kind: "no-firmware-answer", message: "x" } }).slice(1, 2), ["warn:No bridge firmware"]);
assert.deepEqual(stateOf({ phase: "flashing", esp: null }).slice(1, 2), ["busy:Flashing"]);
assert.deepEqual(stateOf({ phase: "detecting", esp: null }).slice(1, 2), ["busy:Reading the chip"]);
assert.deepEqual(chainOf(state({ esp: esp({ state: 4, leds: 1 }, { firmware_outdated: true }) }), 250)[1].state, "warn", "an old firmware is a warning");
assert.equal(chainOf(state({ esp: esp(null) }), 250)[1].line1, "COM5 · waiting", "the board has not answered STATUS yet");
assert.equal(chainOf(state({ controller: null, running: true, esp: esp({ state: 4, leds: 1 }) }), null)[0].state, "warn", "no controller while the Switch is connected is a fault, not a standby");
assert.match(chainOf(state({ esp: esp({ state: 4, leds: 1 }, { info: { version: "0.4.0", implementation: "rust", board_id: "esp32-devkit", chip: "esp32", chip_revision: "v3.1", bd_addr: "7C:BB:8A:13:D7:21", build_tag: null, debug_build: false, dirty_build: false, debug_commands: false, status_led: false, protocol: 2 } }) }), 250)[1].detail, /BD address 7C:BB:8A:13:D7:21/, "the diagnostics left the cards for the tooltip");
assert.match(chainOf(state(), 250)[0].detail, /054C:0CE6/, "the USB id is in the controller's tooltip");

// --- the band for every problem keeps the headline and the action of describe() -------------------------------------------------------------------
{
  const busy = bandOf(state({ esp: null, link_problem: { kind: "port-busy", message: "" } }), null);
  assert.deepEqual([busy.title, busy.tone, busy.action?.kind], ["COM5 is used by another program", "warn", "retry"]);
  const flashing = bandOf(state({ phase: "flashing", esp: null }), null);
  assert.deepEqual([flashing.flashing, flashing.tone], [true, "busy"]);
  const stopped = bandOf(state({ running: false, phase: "stopped", controller: null, esp: null }), null);
  assert.deepEqual([stopped.title, stopped.action?.kind, stopped.leds], ["Stopped", "start", null]);
  const idle = bandOf(state({ phase: "ready", esp: esp({ state: 0, leds: 0 }) }), 250);
  assert.equal(idle.leds, null, "the Switch set no lights yet: no row of dead lights");
  assert.equal(idle.playing, false, "not playing before the Switch is connected");
  assert.match(idle.title, /Switch not connected/);
  const err = bandOf(state({ error: "The controller thread stopped" }), null);
  assert.deepEqual([err.tone, err.action?.kind], ["error", "retry"]);
}

// --- the latency card --------------------------------------------------------------------------------------------------------------------------------
const sec: LatencySecond = {
  t: 1,
  pad_rate: 250,
  interval_ms: null,
  pc_ms: { mean: 0.03, max: 0.1 },
  rtt_ms: { mean: 1.23, min: 1, max: 2 },
  esp: { accepted: 249, refused: 1, inputs: 250, wait_avg_us: 1400, wait_max_us: 3800, enq_avg_us: 130, enq_max_us: 260, sniff_slots: 0, gap_ms: 6, mode: 1, gyro: 2, allow_sniff: 0, eff_gap_ms: 6 },
  bad_writes: 0,
  keepalives: 0,
  est_ms: 2.8,
};
assert.deepEqual(latencyParts(sec), { est: 2.8, rtt: 1.23, pc: 0.03, board: 1.53 }, "round trip, this PC, and the board's wait plus enqueue");
assert.deepEqual(latencyParts({ ...sec, rtt_ms: null, esp: null, pc_ms: null, est_ms: null }), { est: null, rtt: null, pc: null, board: null }, "no link: n/a");
assert.deepEqual(latencyParts(null), { est: null, rtt: null, pc: null, board: null });

// --- the touchpad card ---------------------------------------------------------------------------------------------------------------------------------
assert.equal(touchHeading({ mode: "default", stick: "right" }), "Capture button");
assert.equal(touchHeading({ mode: "joystick", stick: "right" }), "Moves the right stick");
assert.equal(touchHeading({ mode: "joystick", stick: "left" }), "Moves the left stick");
const frame = (down: boolean, touch: LiveFrame["touch"]): LiveFrame => ({
  ps: { lx: 128, ly: 128, rx: 128, ry: 128, l2: 0, r2: 0, hat: 8, buttons: 0, touch: [[down, 1, 960, 540], [false, 0, 0, 0]] },
  sw: { buttons: [0, 0, 0], ls: [2048, 2048], rs: [2048, 2048] },
  imu: { accel: [0, 0, 0], gyro: [0, 0, 0] },
  stalled: false,
  pad_hz: 250,
  touch,
  raw: null,
});
assert.equal(touchReadout(null, { mode: "joystick" }), "no controller");
assert.equal(touchReadout(frame(true, { out: [0.3, 0.4], m: 0.62, c: 0.5, speed: 1 }), { mode: "joystick" }), "Finger now: 62 % → push 50 %", "the length of the push (0.3, 0.4) is 0.5");
assert.equal(touchReadout(frame(false, { out: [0, 0], m: 0, c: 0, speed: 0 }), { mode: "joystick" }), "No finger on the pad");
assert.equal(touchReadout(frame(true, null), { mode: "default" }), "Finger on the pad", "Capture button: only whether a finger is down");
assert.equal(touchReadout(frame(false, null), { mode: "default" }), "No finger on the pad");
console.log("live ok");
