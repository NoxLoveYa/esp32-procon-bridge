import assert from "node:assert/strict";
import { accelG, axisUnit, buttonMask, gyroDps, hatDirections, isDown, psStick, switchLabel, switchStick } from "./pad";

// bits
const m = buttonMask("cross", "r1", "touchpad");
assert.ok(isDown(m, "cross") && isDown(m, "r1") && isDown(m, "touchpad"), "pressed buttons read as down");
assert.ok(!isDown(m, "circle") && !isDown(m, "l1"), "the others do not");
assert.equal(buttonMask(), 0);

// labels: positional keeps the place, label keeps the name (the Python reference's convert.py map_buttons)
assert.deepEqual(["cross", "circle", "square", "triangle"].map((b) => switchLabel(b as never, "positional")), ["B", "A", "Y", "X"]);
assert.deepEqual(["cross", "circle", "square", "triangle"].map((b) => switchLabel(b as never, "label")), ["A", "B", "X", "Y"]);
assert.deepEqual(["l1", "r1", "l2", "r2", "create", "options", "ps", "touchpad"].map((b) => switchLabel(b as never, "positional")), ["L", "R", "ZL", "ZR", "−", "+", "Home", "Capture"]);

// hat
assert.deepEqual(hatDirections(8), [], "neutral");
assert.deepEqual(hatDirections(0), ["up"]);
assert.deepEqual(hatDirections(3), ["down", "right"]);
assert.deepEqual(hatDirections(7), ["up", "left"]);
assert.deepEqual(hatDirections(9), [], "out of range is neutral");

// sticks
assert.equal(axisUnit(128), 0);
assert.equal(axisUnit(0), -1);
assert.equal(axisUnit(255), 1);
assert.deepEqual(psStick(128, 128), { x: 0, y: 0 }, "centre");
assert.equal(psStick(255, 0).x > 0.7 && psStick(255, 0).y > 0.7, true, "right and up is up-right");
const corner = psStick(255, 0);
assert.ok(Math.abs(Math.hypot(corner.x, corner.y) - 1) < 1e-12, "the corner is clamped to the unit circle");
assert.equal(psStick(0, 128).x, -1, "full left");
assert.equal(switchStick(2048, 2048).x, 0);
assert.equal(switchStick(2048 + 1792, 2048 - 1792).y, -1, "Switch 12-bit edge is +-1792");

// IMU units
assert.ok(Math.abs(accelG(4096) - 1) < 1e-12, "4096 LSB is 1 G");
assert.ok(Math.abs(accelG(4038) - 0.98584) < 1e-4, "resting Z");
assert.ok(Math.abs(gyroDps(13371 / 936) - 1) < 1e-12, "14.2842 LSB is 1 deg/s");
console.log("pad ok");
