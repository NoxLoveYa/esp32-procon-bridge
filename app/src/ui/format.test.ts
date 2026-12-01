import assert from "node:assert/strict";
import type { BridgeState, LatencySecond } from "../api";
import { diffHex, dps, footerText, g3, hexBytes, ms, num, vidpid } from "./format";

assert.deepEqual(hexBytes("01ff7a"), ["01", "ff", "7a"]);
assert.deepEqual(hexBytes(""), []);
assert.deepEqual(diffHex(null, "0102"), [false, false], "the first report has nothing to differ from");
assert.deepEqual(diffHex("0102", "0103"), [false, true]);
assert.deepEqual(diffHex("0102", "010203"), [false, false, true], "a longer report: the extra byte is new");

assert.equal(vidpid(0x054c, 0x0ce6), "054C:0CE6");
assert.equal(vidpid(0x1b1c, 0x3a29), "1B1C:3A29");
assert.equal(vidpid(0x10c4, 0xea60), "10C4:EA60");

assert.equal(num(2.7149), "2.71");
assert.equal(num(null), "n/a");
assert.equal(num(NaN), "n/a");
assert.equal(ms(1.18), "1.18 ms");
assert.equal(ms(null), "n/a");
assert.equal(dps(0), "0.0", "zero has no sign");
assert.equal(dps(-0.01), "0.0", "a tiny negative is not -0.0");
assert.equal(dps(12.34), "+12.3");
assert.equal(dps(-250), "-250.0");
assert.equal(g3(0.98584), "+0.986");
assert.equal(g3(-0.168), "-0.168");

const bridge: BridgeState = {
  running: true,
  phase: "streaming",
  priority: null,
  controller: { name: "DualSense", vid: 0x054c, pid: 0x0ce6, layout: "dualsense", bus: "usb", calibration: "device", rumble: true },
  controller_hint: null,
  esp: { port: "COM5", chip: "ESP32", status: { state: 4, leds: 1 }, firmware: null, firmware_outdated: false, info: null, protocol: null },
  link_problem: null,
  pairing: { step: "idle", message: null },
  config: [],
  eff_gap_ms: null,
  candidates: { pads: [], ports: [] },
  error: null,
  board: null,
  detect: { status: "idle", message: null, facts: null, candidates: [] },
};
const sec: LatencySecond = {
  t: 5,
  pad_rate: 250.2,
  interval_ms: null,
  pc_ms: null,
  rtt_ms: { mean: 1.18, min: 1, max: 2 },
  esp: { accepted: 1, refused: 0, inputs: 1, wait_avg_us: 1, wait_max_us: 1, enq_avg_us: 1, enq_max_us: 1, sniff_slots: 0, gap_ms: 8, mode: 0, gyro: 1, allow_sniff: 0, eff_gap_ms: 8 },
  bad_writes: 0,
  keepalives: 0,
  est_ms: 2.71,
};
assert.equal(footerText(bridge, sec), "Streaming · 250 Hz · est 2.71 ms · rtt 1.18 ms · refused 0");
assert.equal(footerText(bridge, null), "Streaming", "no latency second yet");
assert.equal(footerText({ ...bridge, running: false, phase: "stopped" }, sec), "Stopped", "stopped shows no numbers");
assert.equal(footerText(null, null), "Starting…");
assert.equal(footerText(bridge, { ...sec, rtt_ms: null, esp: null, est_ms: null }), "Streaming · 250 Hz", "missing parts are left out");
console.log("format ok");
