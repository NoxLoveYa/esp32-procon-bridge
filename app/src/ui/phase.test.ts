import assert from "node:assert/strict";
import type { BridgeState, SwitchState } from "../api";
import { describe, HOLDERS, STANDBY } from "./phase";

const pad = { name: "DualSense", vid: 0x054c, pid: 0x0ce6, layout: "dualsense" as const, bus: "usb" as const, calibration: "device" as const, rumble: true };
const port = { name: "COM5", vid: 0x10c4, pid: 0xea60, description: "CP210x", serial: null };

function bridge(over: Partial<BridgeState> = {}, state: SwitchState | null = null, leds = 0): BridgeState {
  return {
    running: true,
    phase: "ready",
    priority: "mmcss-games-high",
    controller: pad,
    controller_hint: null,
    esp: { port: "COM5", chip: "ESP32", status: state === null ? null : { state, leds }, firmware: null, firmware_outdated: false, info: null, protocol: null },
    link_problem: null,
    pairing: { step: "idle", message: null },
    config: [],
    eff_gap_ms: null,
    candidates: { pads: [], ports: [port] },
    error: null,
    board: null,
    detect: { status: "idle", message: null, facts: null, candidates: [] },
    ...over,
  };
}

const v = (b: BridgeState) => describe(b);

// stopped wins over everything
let r = v(bridge({ running: false, phase: "stopped", error: "x" }));
assert.deepEqual([r.headline, r.action?.kind, r.word, r.dot], ["Stopped", "start", "Stopped", ""]);

// flashing
r = v(bridge({ phase: "flashing" }));
assert.equal(r.headline, "Flashing firmware: do not unplug the board");
assert.equal(r.action, null, "nothing to click while flashing");
assert.equal(r.tone, "busy");

// reading the chip releases the port, whether the bridge runs or not
r = v(bridge({ phase: "detecting", esp: null }));
assert.deepEqual([r.headline, r.tone, r.action, r.word, r.dot], ["Reading the chip of the board: the ESP32 restarts", "busy", null, "Detecting", "warn"]);
r = v(bridge({ running: false, phase: "detecting", esp: null }));
assert.equal(r.headline, "Reading the chip of the board: the ESP32 restarts");

// a chip that was read and cannot run the bridge: no flash action, the sentence is the detail
const s3 = "ESP32-S3 has Bluetooth LE only, not Bluetooth Classic, which a Switch Pro Controller needs. Use a classic ESP32 board (ESP32-WROOM-32).";
r = v(
  bridge({
    phase: "link-open",
    esp: null,
    link_problem: { kind: "no-firmware-answer", message: "A USB-serial chip answers." },
    board: null,
    detect: { status: "unsupported", message: s3, facts: { chip: "esp32s3", summary: "ESP32-S3 v0.1, 8MB, 2 cores", mac: null }, candidates: [] },
  }),
);
assert.deepEqual([r.headline, r.action, r.detail], ["This board's chip cannot run the bridge", null, s3]);

// error sentence with Retry
r = v(bridge({ phase: "error", error: "The pad thread stopped: boom" }));
assert.deepEqual([r.headline, r.tone, r.action?.kind, r.dot], ["The pad thread stopped: boom", "error", "retry", "error"]);

// no port candidates
r = v(bridge({ phase: "searching", esp: null, candidates: { pads: [], ports: [] } }));
assert.equal(r.headline, "No ESP32 found: plug in the board (CP2102 or CH340 USB-serial)");
assert.equal(r.action, null);

// port busy names the port and the holders
r = v(bridge({ phase: "searching", esp: null, link_problem: { kind: "port-busy", message: "" } }));
assert.equal(r.headline, "COM5 is used by another program");
assert.equal(r.detail, HOLDERS);
assert.equal(r.action?.kind, "retry");
r = v(bridge({ esp: null, link_problem: { kind: "port-busy", message: "PlatformIO monitor has it" } }));
assert.equal(r.detail, "PlatformIO monitor has it", "the backend's own sentence wins");

// no firmware, outdated
r = v(bridge({ phase: "link-open", link_problem: { kind: "no-firmware-answer", message: "A USB-serial chip answers." } }));
assert.deepEqual([r.headline, r.action?.kind], ["The board answers but runs no bridge firmware", "flash"]);
const old = bridge({}, 4, 1);
old.esp!.firmware_outdated = true;
assert.deepEqual([v(old).headline, v(old).action?.kind], ["The ESP32 firmware is older than this app", "flash"]);

// lost link
r = v(bridge({ link_problem: { kind: "lost", message: "The ESP32 was unplugged." } }));
assert.deepEqual([r.headline, r.action?.kind], ["The ESP32 was unplugged.", "retry"]);

// no controller carries the hint
const PC_MODE = "The SCUF receiver is in PC mode: switch it to PS5 mode for gyro.";
r = v(bridge({ controller: null, controller_hint: PC_MODE }, null));
assert.equal(r.headline, "No controller: connect the SCUF receiver in PS5 mode, a DualSense or a DualShock 4");
assert.equal(r.detail, PC_MODE);

// no controller, the ESP32 answers STATUS 0: it is in standby (no INPUT, so it keeps out of the Switch's sight)
r = v(bridge({ controller: null }, 0));
assert.deepEqual([r.headline, r.tone, r.action], [STANDBY, "neutral", null]);
assert.equal(r.headline, "Standby: connect a controller to show up on the Switch");
r = v(bridge({ controller: null, controller_hint: PC_MODE }, 0));
assert.deepEqual([r.headline, r.detail], [STANDBY, PC_MODE], "the hint stays");
r = v(bridge({ controller: null }, 2));
assert.match(r.headline, /^No controller:/, "other STATUS values keep the plain sentence");

// STATUS steps
r = v(bridge({}, 0));
assert.deepEqual([r.headline, r.action?.kind], ["ESP32 ready, Switch not connected: press a button on the controller to reconnect", "pair"]);
r = v(bridge({}, 1));
assert.equal(r.headline, "Discoverable: on the Switch 2 open Controllers › Change Grip/Order, then press L + R");
assert.equal(r.action?.kind, "cancel-pair");
r = v(bridge({}, 2));
assert.deepEqual([r.headline, r.action], ["Connecting to the Switch…", null]);
r = v(bridge({}, 3));
assert.equal(r.headline, "Handshake with the Switch…");
r = v(bridge({ phase: "streaming" }, 4, 0x01));
assert.deepEqual([r.headline, r.tone, r.action?.kind, r.dot, r.word], ["Streaming · player 1", "ok", "stop", "live", "Streaming"]);
r = v(bridge({ phase: "streaming" }, 4, 0x07));
assert.equal(r.headline, "Streaming · player 3");

// pairing before a controller exists: pairing needs only the link
r = v(bridge({ controller: null, pairing: { step: "discoverable", message: null } }, 1));
assert.equal(r.action?.kind, "cancel-pair", "the pair step is shown without a pad");
r = v(bridge({ pairing: { step: "asking", message: null } }, 0));
assert.equal(r.headline, "Asking the ESP32 to become discoverable…");
r = v(bridge({ pairing: { step: "failed", message: "The ESP32 never entered pairing." } }, 0));
assert.deepEqual([r.headline, r.tone, r.action?.kind], ["The ESP32 never entered pairing.", "warn", "pair"]);

// the link is not up yet
r = v(bridge({ phase: "searching", esp: null }));
assert.equal(r.headline, "Looking for the ESP32…");
r = v(bridge({ phase: "link-open" }, null));
assert.equal(r.headline, "Waiting for the ESP32 to answer…");

console.log("phase ok");
