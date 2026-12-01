import assert from "node:assert/strict";
import type { LiveFrame } from "../api";
import { GYRO_LSB_PER_DPS } from "./pad";
import {
  ARCS,
  AXES,
  DEAD_DPS,
  FULL_DPS,
  LEAN_MAX,
  arcArrow,
  arcTrack,
  arrowDir,
  arrowLevel,
  gravityAngles,
  leanOf,
  motionOf,
  rateText,
  retilt,
  smooth,
  switchImu,
  untilt,
  type Motion,
} from "./motion";

const near = (a: number, b: number, tol = 0.2): boolean => Math.abs(a - b) <= tol;
const still: Motion = { yaw: 0, pitch: 0, roll: 0, pitchAngle: 0, rollAngle: 0 };
const imu = (accel: [number, number, number], gyro: [number, number, number]): LiveFrame["imu"] => ({ accel, gyro });
/** One degree per second, in the sample's units. */
const DPS = GYRO_LSB_PER_DPS;

// --- the mounting tilt ----------------------------------------------------------------------------------------------------
{
  const [x, z] = untilt(...retilt(300, 4000));
  assert.ok(near(x, 300, 1e-9) && near(z, 4000, 1e-9), "retilt then untilt is the identity");
  // a pad flat on a table reads (-688, 0, 4038) (bridge-core imu.rs, PROTOCOL.md): untilted it is straight up
  const [fx, fz] = untilt(-688, 4038);
  assert.ok(near(fx, 0, 1) && near(fz, 4096, 1), "the resting sample is 1 G straight up once the mounting tilt is out");
}

// --- the axes of a pad held normally -------------------------------------------------------------------------------------------
{
  const rest = imu([-688, 0, 4038], [0, 0, 0]);
  const m = motionOf(rest)!;
  assert.ok(near(m.yaw, 0) && near(m.pitch, 0) && near(m.roll, 0), "flat and still: no rotation");
  assert.ok(near(m.pitchAngle, 0, 0.1) && near(m.rollAngle, 0, 0.1), "flat: level");

  // gyro in the Pro Controller frame, the mounting tilt applied (imu.rs: tilt(x, y, z) = (x cos - z sin, y, x sin + z cos))
  const turned = (x: number, y: number, z: number): Motion => {
    const [gx, gz] = retilt(x * DPS, z * DPS);
    return motionOf(imu([-688, 0, 4038], [Math.round(gx), Math.round(y * DPS), Math.round(gz)]))!;
  };
  const yawLeft = turned(0, 0, 100);
  assert.ok(near(yawLeft.yaw, 100) && near(yawLeft.pitch, 0) && near(yawLeft.roll, 0), "gyro Z > 0 is yaw to the left (imu.rs)");
  const pitchForward = turned(0, 100, 0);
  assert.ok(near(pitchForward.pitch, 100) && near(pitchForward.yaw, 0) && near(pitchForward.roll, 0), "gyro Y > 0 is the front dipping");
  const rollRight = turned(100, 0, 0);
  assert.ok(near(rollRight.roll, 100) && near(rollRight.yaw, 0) && near(rollRight.pitch, 0), "gyro X > 0 is the right side going down");
  // the mounting tilt leaks X into Z unless it is taken out: 100 dps of roll must not read as yaw
  assert.ok(Math.abs(rollRight.yaw) < 0.5, "the 9.67 deg mounting tilt does not turn a roll into a yaw");

  // the PlayStation axes the pad reports (X = -z, Y = -x, Z = +y) land on the same three words: turning the pad left is +y
  const ps = (gyroPs: [number, number, number]): Motion => {
    const [x, y, z] = [-gyroPs[2], -gyroPs[0], gyroPs[1]];
    const [gx, gz] = retilt(x * DPS, z * DPS);
    return motionOf(imu([-688, 0, 4038], [Math.round(gx), Math.round(y * DPS), Math.round(gz)]))!;
  };
  assert.ok(near(ps([0, 100, 0]).yaw, 100), "pad +y (up) is the yaw to the left");
  assert.ok(near(ps([100, 0, 0]).pitch, -100), "pad +x (right) is the front rising: pitch back");
  assert.ok(near(ps([0, 0, 100]).roll, -100), "pad +z (toward you) is the left side going down: roll left");
}

// --- gravity -------------------------------------------------------------------------------------------------------------------
{
  const [p, r] = gravityAngles(0, 0, 1);
  assert.ok(near(p, 0, 1e-9) && near(r, 0, 1e-9), "level");
  const front = gravityAngles(-0.5, 0, Math.sqrt(0.75));
  assert.ok(near(front[0], 30, 1e-6) && near(front[1], 0, 1e-6), "-X is the front down: +30 pitch");
  const back = gravityAngles(0.5, 0, Math.sqrt(0.75));
  assert.ok(near(back[0], -30, 1e-6), "+X is the front up: -30 pitch");
  const right = gravityAngles(0, 0.5, Math.sqrt(0.75));
  assert.ok(near(right[1], 30, 1e-6) && near(right[0], 0, 1e-6), "+Y (the left) up is the right side down: +30 roll");
  assert.deepEqual(gravityAngles(0, 0, 0), [0, 0], "no gravity: level");
  assert.deepEqual(gravityAngles(0.05, 0.05, 0.05), [0, 0], "too short to be gravity: level");
  assert.ok(near(gravityAngles(-3, 0, 0)[0], 90, 1e-9), "a vector longer than 1 G is read by its direction, and cannot leave +-90");
  // from a whole sample
  const m = motionOf(switchImu({ ...still, pitchAngle: 20, rollAngle: -10 }))!;
  assert.ok(near(m.pitchAngle, 20, 0.1) && near(m.rollAngle, -10, 0.1), "the attitude round-trips through the Switch sample");
}

// --- a sample ------------------------------------------------------------------------------------------------------------------
assert.equal(motionOf(null), null, "no sample");
assert.equal(motionOf(undefined), null);
assert.equal(motionOf(imu([0, 0, 0], [0, 0, 0])), null, "all zeros: no sensor");
assert.notEqual(motionOf(imu([0, 0, 0], [0, 0, 5])), null, "a stalled gyro (0) with the accel held is still a sample");
{
  const m: Motion = { yaw: -45, pitch: 120, roll: 7, pitchAngle: 14, rollAngle: -22 };
  const back = motionOf(switchImu(m))!;
  for (const k of ["yaw", "pitch", "roll"] as const) assert.ok(near(back[k], m[k], 0.1), `${k} round-trips`);
  assert.ok(near(back.pitchAngle, 14, 0.1) && near(back.rollAngle, -22, 0.1), "and the attitude");
}

// --- how strong an arrow is ------------------------------------------------------------------------------------------------------
assert.equal(arrowLevel(0), 0);
assert.equal(arrowLevel(DEAD_DPS), 0, "the dead band edge is still off");
assert.equal(arrowLevel(-DEAD_DPS), 0);
assert.equal(arrowLevel(DEAD_DPS - 0.1), 0, "inside the dead band: nothing");
assert.equal(arrowLevel(3), 0, "a pad on a table");
assert.ok(arrowLevel(DEAD_DPS + 1) > 0 && arrowLevel(DEAD_DPS + 1) < 0.2, "just outside it, a faint arrow, no pop");
assert.equal(arrowLevel(FULL_DPS), 1);
assert.equal(arrowLevel(FULL_DPS * 3), 1, "capped");
assert.equal(arrowLevel(-90), arrowLevel(90), "the sign does not change the strength");
assert.ok(arrowLevel(30) < arrowLevel(60) && arrowLevel(60) < arrowLevel(120), "rising with the rate");
assert.ok(arrowLevel(40) > 0.35, "a gentle turn shows (square root)");
assert.equal(arrowLevel(Number.NaN), 0, "a missing number is no arrow");
assert.equal(arrowLevel(5, 2, 10), Math.sqrt(3 / 8), "the band and the full rate are parameters");

// --- which way ---------------------------------------------------------------------------------------------------------------------
assert.equal(arrowDir(50), 1);
assert.equal(arrowDir(-50), -1);
assert.equal(arrowDir(50, -1), -1, "fwd flips the arc's direction");
assert.equal(arrowDir(-50, -1), 1);
assert.equal(arrowDir(DEAD_DPS), 0, "no direction inside the dead band");
assert.equal(arrowDir(-3), 0);
assert.equal(arrowDir(Number.NaN), 0);

// --- the lean ------------------------------------------------------------------------------------------------------------------------
assert.equal(leanOf(0), 0);
assert.equal(leanOf(10), 5, "half the pad's angle");
assert.equal(leanOf(-10), -5);
assert.equal(leanOf(24), LEAN_MAX, "reaches the limit at 24 deg");
assert.equal(leanOf(60), LEAN_MAX, "and stays there");
assert.equal(leanOf(-90), -LEAN_MAX);
assert.equal(leanOf(30, 5, 1), 5, "limit and gain are parameters");

// --- smoothing -----------------------------------------------------------------------------------------------------------------------
assert.equal(smooth(10, 20, 0, 100), 10, "no time, no step");
assert.equal(smooth(10, 20, -5, 100), 10, "time never runs backward");
assert.equal(smooth(10, 20, 16, 0), 20, "no time constant: straight to the target");
assert.ok(near(smooth(0, 100, 100, 100), 100 * (1 - Math.exp(-1)), 1e-9), "63 % after one time constant");
assert.ok(smooth(0, 100, 16, 100) < smooth(0, 100, 32, 100), "a longer step goes further");
assert.equal(smooth(5, 5, 16, 100), 5, "at the target it stays");
{
  // the same time in one step or in many gives the same answer: the follow does not depend on the frame rate
  let v = 0;
  for (let i = 0; i < 10; i++) v = smooth(v, 100, 10, 100);
  assert.ok(near(v, smooth(0, 100, 100, 100), 1e-9), "frame rate independent");
}
{
  let v = 80;
  for (let i = 0; i < 60; i++) v = smooth(v, 0, 16, 90);
  assert.ok(Math.abs(v) < 0.05, "it settles on the target");
}

// --- the arcs ------------------------------------------------------------------------------------------------------------------------
{
  const pts = (d: string): number[] => (d.match(/-?\d+\.?\d*/g) ?? []).map(Number);
  const coords = (d: string): [number, number][] => {
    const n = pts(d);
    const out: [number, number][] = [];
    for (let i = 0; i + 1 < n.length; i += 2) out.push([n[i], n[i + 1]]);
    return out;
  };
  for (const axis of AXES) {
    for (const spec of ARCS[axis]) {
      for (const level of [0, 0.5, 1]) {
        for (const dir of [1, -1] as const) {
          const a = arcArrow(spec, dir, level);
          assert.ok(a.line.startsWith("M") && a.head.startsWith("M") && a.head.endsWith("Z"), `${axis}: a line and a closed head`);
          assert.ok(!/NaN|Infinity/.test(a.line + a.head), `${axis}: finite numbers`);
          // everything is inside the drawing (and in the free spaces of the body: nothing above the top or below the bottom)
          for (const [x, y] of coords(a.line.replace(/A[\d. ]+ 0 0 [01] /, "L")).concat(coords(a.head))) {
            assert.ok(x > 40 && x < 360 && y > 0 && y < 280, `${axis} ${dir} ${level}: ${x},${y} inside the drawing`);
          }
        }
      }
      assert.ok(!/NaN/.test(arcTrack(spec)), `${axis}: the track`);
    }
  }
  const yawLeft = arcArrow(ARCS.yaw[0], arrowDir(50, ARCS.yaw[0].fwd) as 1 | -1, 1);
  const yawRight = arcArrow(ARCS.yaw[0], arrowDir(-50, ARCS.yaw[0].fwd) as 1 | -1, 1);
  const tipX = (a: { head: string }): number => coords(a.head)[0][0];
  assert.ok(tipX(yawLeft) < 200 && tipX(yawRight) > 200, "yaw: the head is left of the middle for a left turn, right of it for a right turn");
  const rollRight = arcArrow(ARCS.roll[0], arrowDir(50, ARCS.roll[0].fwd) as 1 | -1, 1);
  const rollLeft = arcArrow(ARCS.roll[0], arrowDir(-50, ARCS.roll[0].fwd) as 1 | -1, 1);
  assert.ok(tipX(rollRight) > 200 && tipX(rollLeft) < 200, "roll: the head is on the right for a roll to the right");
  const tipY = (a: { head: string }): number => coords(a.head)[0][1];
  for (const spec of ARCS.pitch) {
    const fwd = arcArrow(spec, arrowDir(50, spec.fwd) as 1 | -1, 1);
    const back = arcArrow(spec, arrowDir(-50, spec.fwd) as 1 | -1, 1);
    assert.ok(tipY(fwd) < spec.cy && tipY(back) > spec.cy, `pitch at x ${spec.cx}: the head is up for forward, down for back`);
  }
  // a stronger rate draws a longer arc
  const chord = (level: number): number => {
    const [[x0, y0], [x1, y1]] = coords(arcArrow(ARCS.yaw[0], 1, level).line.replace(/A[\d. ]+ 0 0 [01] /, "L"));
    return Math.hypot(x1 - x0, y1 - y0);
  };
  assert.ok(chord(0) < chord(0.5) && chord(0.5) < chord(1), "the arc grows with the rate");
}

// --- the readout ---------------------------------------------------------------------------------------------------------------------
assert.deepEqual(rateText("yaw", 42.4), { glyph: "←", value: "42" }, "yaw left");
assert.deepEqual(rateText("yaw", -42.6), { glyph: "→", value: "43" }, "yaw right, rounded");
assert.deepEqual(rateText("pitch", 100), { glyph: "↑", value: "100" }, "pitch forward is up, as the arrow");
assert.deepEqual(rateText("pitch", -100), { glyph: "↓", value: "100" });
assert.deepEqual(rateText("roll", 12), { glyph: "→", value: "12" }, "roll right");
assert.deepEqual(rateText("roll", -12), { glyph: "←", value: "12" });
assert.deepEqual(rateText("roll", 3), { glyph: "", value: "3" }, "inside the dead band: the number, no direction");
assert.deepEqual(rateText("roll", -0.2), { glyph: "", value: "0" }, "never -0");
console.log("motion ok");
