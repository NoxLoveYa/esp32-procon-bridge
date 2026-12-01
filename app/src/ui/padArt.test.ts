import assert from "node:assert/strict";
import type { LiveFrame } from "../api";
import { buttonMask } from "./pad";
import {
  STICK_TRAVEL,
  VIEW,
  artShape,
  blankState,
  capOffset,
  geoOf,
  mirrorBumper,
  mirrorPath,
  padFamily,
  padFrameState,
  paddlesPerGrip,
  symmetricPath,
  thresholdLevel,
  touchArrow,
  touchSpot,
  triggerLevel,
  triggerPressed,
  type PadIdentity,
} from "./padArt";

const id = (name: string, vid: number, pid: number, layout: PadIdentity["layout"] = "dualsense"): PadIdentity => ({ name, vid, pid, layout });

// --- family ---------------------------------------------------------------------------------------------------------------
assert.equal(padFamily(null), "generic", "no controller");
assert.equal(padFamily(id("DualSense Wireless Controller", 0x054c, 0x0ce6)), "dualsense");
assert.equal(padFamily(id("DualSense Edge Wireless Controller", 0x054c, 0x0df2)), "edge", "Edge by VID:PID");
assert.equal(padFamily(id("Wireless Controller", 0x054c, 0x0000)), "dualsense", "another Sony pid with a DualSense report");
assert.equal(padFamily(id("DualSense Edge Wireless Controller", 0x1234, 0x0001)), "edge", "Edge by name behind an adapter");
assert.equal(padFamily(id("SCUF Omega receiver", 0x1b1c, 0x3a29)), "scuf", "the SCUF receiver in PS5 mode");
assert.equal(padFamily(id("Gamepad", 0x1b1c, 0x3a29)), "scuf", "Corsair VID alone");
assert.equal(padFamily(id("SCUF Omega", 0x2222, 0x0003)), "scuf", "by name");
assert.equal(padFamily(id("Wireless Controller", 0x054c, 0x09cc, "ds4")), "ds4");
assert.equal(padFamily(id("USB Gamepad", 0x0079, 0x0011, "ds4")), "ds4", "the report layout decides, whatever the VID:PID");
assert.equal(padFamily(id("USB Gamepad", 0x0079, 0x0011)), "generic", "an unknown adapter with a DualSense report");
assert.deepEqual(["dualsense", "generic", "edge", "scuf", "ds4"].map((f) => paddlesPerGrip(f as never)), [0, 0, 1, 2, 0]);
assert.deepEqual(["dualsense", "generic", "edge", "scuf", "ds4"].map((f) => artShape(f as never)), ["dualsense", "dualsense", "dualsense", "dualsense", "ds4"]);

// --- paths ----------------------------------------------------------------------------------------------------------------
assert.equal(mirrorPath("M10 20L30 40C1 2 3 4 5 6Q7 8 9 10Z"), "M390 20L370 40C399 2 397 4 395 6Q393 8 391 10Z");
assert.equal(mirrorPath(mirrorPath("M10.5 20L30 40C1 2 3 4 5 6Z")), "M10.5 20L30 40C1 2 3 4 5 6Z", "mirroring twice is the identity");
const sym = symmetricPath([200, 50], [[170, 50, 140, 52, 110, 60], [80, 70, 60, 110, 70, 150], [90, 170, 150, 180, 200, 180]]);
assert.ok(sym.startsWith("M200 50C170 50") && sym.endsWith("Z"), "starts on the middle line and closes");
// every x of the outline has its mirror image in the outline
const xs = (sym.match(/(-?\d+\.?\d*) (-?\d+\.?\d*)/g) ?? []).map((p) => p.split(" ").map(Number) as [number, number]);
for (const [x, y] of xs) assert.ok(xs.some(([mx, my]) => Math.abs(mx - (VIEW.w - x)) < 1e-9 && Math.abs(my - y) < 1e-9), `point ${x},${y} has its mirror`);
for (const f of ["dualsense", "ds4"] as const) {
  const g = geoOf(f);
  const pts = (g.body.match(/(-?\d+\.?\d*) (-?\d+\.?\d*)/g) ?? []).map((p) => p.split(" ").map(Number));
  assert.ok(pts.every(([x, y]) => x >= 0 && x <= VIEW.w && y >= 0 && y <= VIEW.h), `${f}: the body is inside the drawing`);
  assert.ok(pts.some(([x]) => x === VIEW.w - 17 || x === VIEW.w - 12), `${f}: the outline reaches the right side`);
  assert.equal(g.zr, mirrorPath(g.zl), `${f}: ZR mirrors ZL`);
  assert.equal(g.r1.cx, VIEW.w - g.l1.cx, `${f}: R mirrors L`);
  assert.equal(g.r1.rot, -g.l1.rot);
  // the controls sit on the body: between the shoulder line and the bottom of the sticks' bodies
  for (const [x, y] of [g.dpad, g.face, g.sticks.l, g.sticks.r, g.home]) assert.ok(x > 40 && x < VIEW.w - 40 && y > 60 && y < 230, `${f}: control at ${x},${y} is on the body`);
  assert.equal(g.sticks.l[0] + g.sticks.r[0], VIEW.w, `${f}: the sticks are symmetric`);
  assert.equal(g.touch.x + g.touch.w / 2, VIEW.w / 2, `${f}: the touchpad is centred`);
}
assert.equal(geoOf("ds4").lightbar !== null && geoOf("dualsense").lightbar === null, true, "only the DualShock 4 draws the light bar");
assert.deepEqual(mirrorBumper({ cx: 100, cy: 5, w: 10, h: 4, rot: 7 }), { cx: 300, cy: 5, w: 10, h: 4, rot: -7 });

// --- a frame --------------------------------------------------------------------------------------------------------------
const frame = (ps: Partial<LiveFrame["ps"]>, touch: LiveFrame["touch"] = null): LiveFrame => ({
  ps: { lx: 128, ly: 128, rx: 128, ry: 128, l2: 0, r2: 0, hat: 8, buttons: 0, touch: [[false, 0, 0, 0], [false, 0, 0, 0]], ...ps },
  sw: { buttons: [0, 0, 0], ls: [2048, 2048], rs: [2048, 2048] },
  imu: { accel: [0, 0, 0], gyro: [0, 0, 0] },
  stalled: false,
  pad_hz: 250,
  touch,
  raw: null,
});

const idle = padFrameState(frame({}), 30);
assert.ok(Object.values(idle.down).every((v) => !v) && Object.values(idle.dpad).every((v) => !v), "nothing held");
assert.deepEqual([idle.l2, idle.r2], [0, 0]);
assert.deepEqual([idle.ls, idle.rs], [{ x: 0, y: 0 }, { x: 0, y: 0 }], "sticks centred");
assert.deepEqual(idle.fingers, [null, null]);
assert.equal(idle.joy, null);
const blank = blankState();
assert.ok(Object.values(blank.down).every((v) => !v), "no frame: nothing held");

const held = padFrameState(frame({ buttons: buttonMask("cross", "r1", "l3", "touchpad", "ps", "create"), hat: 3 }), 30);
assert.deepEqual(
  (["cross", "r1", "l3", "touchpad", "ps", "create", "circle", "l1", "r3", "options", "square", "triangle"] as const).map((b) => held.down[b]),
  [true, true, true, true, true, true, false, false, false, false, false, false],
  "the bits",
);
assert.deepEqual(held.dpad, { up: false, right: true, down: true, left: false }, "hat 3 is down-right");

// ZL and ZR: the bit, or analogue at the press point. The rule is Rust's (`convert.rs`: `l2 >= threshold`), and the press point is 1..255.
assert.equal(padFrameState(frame({ l2: 29 }), 30).down.l2, false, "below the press point");
assert.equal(padFrameState(frame({ l2: 30 }), 30).down.l2, true, "at the press point");
assert.equal(padFrameState(frame({ r2: 1 }), 1).down.r2, true, "a press point of 1");
assert.equal(padFrameState(frame({ r2: 0 }), 1).down.r2, false, "an untouched trigger is not pressed at the lowest press point");
assert.equal(padFrameState(frame({ r2: 255 }), 255).down.r2, true, "nor at the highest, when it is pulled all the way");
for (const analog of [0, 1, 29, 30, 31, 254, 255]) {
  for (const threshold of [1, 30, 255]) assert.equal(triggerPressed(analog, threshold), analog >= threshold, `${analog} against ${threshold}: the same >= as Rust`);
}
assert.equal(padFrameState(frame({ buttons: buttonMask("l2") }), 200).down.l2, true, "the digital click lights it whatever the analogue");
assert.equal(triggerLevel(0, false), 0);
assert.equal(triggerLevel(255, false), 1);
assert.ok(Math.abs(triggerLevel(51, false) - 0.2) < 1e-12);
assert.equal(triggerLevel(10, true), 1, "a click is a full trigger");
assert.equal(triggerLevel(999, false), 1, "clamped");
assert.equal(padFrameState(frame({ l2: 128 }), 30).l2, 128 / 255);
assert.equal(thresholdLevel(0), 0);
assert.equal(thresholdLevel(255), 1);
assert.equal(thresholdLevel(300), 1, "clamped");
assert.ok(Math.abs(thresholdLevel(30) - 30 / 255) < 1e-12);

// sticks and the cap
const pushed = padFrameState(frame({ lx: 255, ly: 128, rx: 128, ry: 0 }), 30);
assert.equal(pushed.ls.x, 1);
assert.equal(pushed.rs.y, 1, "up is +y");
assert.deepEqual(capOffset({ x: 1, y: 0 }), [STICK_TRAVEL, -0], "right moves the cap right");
assert.deepEqual(capOffset({ x: 0, y: 1 }), [0, -STICK_TRAVEL], "up moves the cap up the screen");
assert.deepEqual(capOffset({ x: 0, y: 0 }).map((v) => v + 0), [0, 0]);

// fingers and the touchpad arrow
const box = { x: 100, y: 60, w: 100, h: 50, r: 5 };
assert.equal(touchSpot(null, false, box), null);
assert.equal(touchSpot([false, 0, 900, 500], false, box), null, "a lifted finger has no spot");
assert.deepEqual(touchSpot([true, 1, 0, 0], false, box), [105, 65], "the top-left corner stays inside the rim");
assert.deepEqual(touchSpot([true, 1, 1920, 1080], false, box), [195, 105], "the bottom-right corner");
assert.deepEqual(touchSpot([true, 1, 960, 540], false, box), [150, 85], "the middle");
assert.deepEqual(touchSpot([true, 1, 960, 471], true, box), [150, 85], "a DualShock 4 pad is 942 high");
assert.deepEqual(touchSpot([true, 1, 5000, -20], false, box), [195, 65], "out of range is clamped");
const two = padFrameState(frame({ touch: [[true, 1, 100, 100], [true, 2, 900, 900]] }), 30);
assert.ok(two.fingers[0] && two.fingers[1], "two fingers");
assert.equal(padFrameState(frame({ touch: [[false, 1, 100, 100], [true, 2, 900, 900]] }), 30).fingers[0], null, "an inactive finger is dropped");

assert.equal(touchArrow(null, 20), null);
assert.equal(touchArrow([0.01, 0.01], 20), null, "too small to see");
const ar = touchArrow([1, 0], 20);
assert.ok(ar && ar.x === 20 && Math.abs(ar.y) < 1e-9, "full right is one arrow length to the right");
const up = touchArrow([0, 0.5], 20);
assert.ok(up && Math.abs(up.x) < 1e-9 && up.y === -10, "half up is half a length up the screen");
const over = touchArrow([3, 4], 20);
assert.ok(over && Math.abs(Math.hypot(over.x, over.y) - 20) < 1e-9, "more than full is clamped to the unit circle");
assert.equal(ar.head.split(" ").length, 3, "the head is a triangle");
assert.equal(padFrameState(frame({}, { out: [0.2, 0.3], m: 0.5, c: 0.4, speed: 1 }), 30).joy?.[1], 0.3, "the joystick output comes with the frame");

console.log("padArt ok");
