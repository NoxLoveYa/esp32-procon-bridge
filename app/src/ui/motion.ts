import type { LiveFrame } from "../api";
import { ACCEL_LSB_PER_G, GYRO_LSB_PER_DPS } from "./pad";

/**
 * The maths behind the motion overlay of the live controller drawing (`components/PadDiagram.tsx`), with no React and no DOM in it:
 * turning the sample the PC sends to the board into yaw, pitch and roll, how strong each arrow is, which way it points, how far the
 * drawing leans, and the arcs the arrows are drawn on.
 *
 * # Axis mapping (source: `bridge-core/src/imu.rs`, "Axis mapping", and `docs/PROTOCOL.md`, "IMU convention")
 *
 * `LiveFrame.imu` is the newest sample in Pro Controller axes: +X toward the triggers (the front), +Y to the left, +Z up, right-hand
 * rule for the gyro. The PC made it from the pad's axes (PlayStation +x right, +y up, +z toward the player: X = -z, Y = -x, Z = +y)
 * and then turned the frame 9.67 deg about Y, the mounting tilt of a real Pro Controller (resting flat it reads accel -688, 0, 4038).
 * Undone first, the axes of a pad held normally (triggers away from you) are
 *
 * ```text
 * yaw   = gyro Z   + = turning left (counter-clockwise seen from above)   imu.rs: "Turning the pad left gives gyro Z > 0"
 * pitch = gyro Y   + = the front dips (tilting forward)                   +Y turns +Z (up) toward +X (the front)
 * roll  = gyro X   + = the right side goes down (tilting right)           +X turns +Y (left) up
 * ```
 *
 * Gravity gives the attitude: resting, accel is +1 G on Z, and a pad whose front dips reads -X, one whose right side is down +Y.
 * The numbers are the PC's, before the board's gyro speed fix (it scales the gyro by the report gap), so they are the pad's real rates.
 */

export interface Motion {
  /** deg/s, + = turning left. */
  yaw: number;
  /** deg/s, + = tilting forward (the front dips). */
  pitch: number;
  /** deg/s, + = tilting right (the right side goes down). */
  roll: number;
  /** deg, from gravity: + = the front is down. */
  pitchAngle: number;
  /** deg, from gravity: + = the right side is down. */
  rollAngle: number;
}

export type Axis = "yaw" | "pitch" | "roll";
export const AXES: readonly Axis[] = ["yaw", "pitch", "roll"];

const TILT = (9.67 * Math.PI) / 180;
const SIN_T = Math.sin(TILT);
const COS_T = Math.cos(TILT);
const DEG = 180 / Math.PI;

/** The pad's mounting tilt taken out again: (X, Z) as the PC sent them -> (X, Z) of the pad held level. */
export const untilt = (x: number, z: number): [number, number] => [x * COS_T + z * SIN_T, -x * SIN_T + z * COS_T];
/** The mounting tilt as the PC puts it in (the inverse of `untilt`). */
export const retilt = (x: number, z: number): [number, number] => [x * COS_T - z * SIN_T, x * SIN_T + z * COS_T];

/** Below this length of gravity (G) the accelerometer says nothing about the attitude (free fall, a stalled or missing sensor). */
const MIN_GRAVITY = 0.25;

/**
 * Pitch and roll in degrees from the gravity vector (G, pad axes: X front, Y left, Z up): the front is down at + pitch, the right side
 * is down at + roll. Not meaningful while the pad is shaken (accel is then more than gravity); the drawing smooths it. A vector too
 * short to be gravity gives level.
 */
export function gravityAngles(ax: number, ay: number, az: number): [number, number] {
  const len = Math.hypot(ax, ay, az);
  if (!(len >= MIN_GRAVITY)) return [0, 0];
  return [Math.asin(Math.max(-1, Math.min(1, -ax / len))) * DEG, Math.atan2(ay, az) * DEG];
}

/**
 * What a sample means: the rates in deg/s and the attitude. `null` for no sample, and for a sample of all zeros (no sensor: a real
 * one always has gravity on it).
 */
export function motionOf(imu: LiveFrame["imu"] | null | undefined): Motion | null {
  if (!imu) return null;
  const { accel, gyro } = imu;
  if (accel.every((v) => v === 0) && gyro.every((v) => v === 0)) return null;
  const [ax, az] = untilt(accel[0] / ACCEL_LSB_PER_G, accel[2] / ACCEL_LSB_PER_G);
  const [gx, gz] = untilt(gyro[0] / GYRO_LSB_PER_DPS, gyro[2] / GYRO_LSB_PER_DPS);
  const [pitchAngle, rollAngle] = gravityAngles(ax, accel[1] / ACCEL_LSB_PER_G, az);
  return { yaw: gz, pitch: gyro[1] / GYRO_LSB_PER_DPS, roll: gx, pitchAngle, rollAngle };
}

/** The sample the PC would send for this motion: the inverse of `motionOf`, for the mock pad and the tests. */
export function switchImu(m: Motion): LiveFrame["imu"] {
  const [p, r] = [m.pitchAngle / DEG, m.rollAngle / DEG];
  // the gravity vector of an attitude (the inverse of `gravityAngles`)
  const [ax, az] = retilt(-Math.sin(p), Math.cos(p) * Math.cos(r));
  const [gx, gz] = retilt(m.roll, m.yaw);
  const to = (v: number, per: number) => Math.round(v * per);
  return {
    accel: [to(ax, ACCEL_LSB_PER_G), to(Math.cos(p) * Math.sin(r), ACCEL_LSB_PER_G), to(az, ACCEL_LSB_PER_G)],
    gyro: [to(gx, GYRO_LSB_PER_DPS), to(m.pitch, GYRO_LSB_PER_DPS), to(gz, GYRO_LSB_PER_DPS)],
  };
}

// --- the arrows ------------------------------------------------------------------------------------------------------------

/** Rates up to this are noise (a pad on a table, a hand at rest): no arrow, deg/s. */
export const DEAD_DPS = 8;
/** At this rate the arrow is at full strength, deg/s. */
export const FULL_DPS = 240;

/**
 * How strong an arrow is for a rate: 0 inside the dead band, then rising from 0 (so an arrow fades in and never pops) to 1 at
 * `FULL_DPS`, on a square root so a gentle turn already shows.
 */
export function arrowLevel(dps: number, dead: number = DEAD_DPS, full: number = FULL_DPS): number {
  const a = Math.abs(dps);
  if (!(a > dead)) return 0;
  return Math.min(1, Math.sqrt((a - dead) / (full - dead)));
}

/** Which way an arrow points: `fwd` (+1 or -1) for a positive rate, the other way for a negative one, 0 inside the dead band. */
export function arrowDir(dps: number, fwd: 1 | -1 = 1, dead: number = DEAD_DPS): 1 | -1 | 0 {
  if (!(Math.abs(dps) > dead)) return 0;
  return (dps > 0 ? fwd : -fwd) as 1 | -1;
}

// --- the lean of the drawing -----------------------------------------------------------------------------------------------

/** The most the drawing leans, degrees. */
export const LEAN_MAX = 12;
/** The drawing leans half as far as the pad (it reaches `LEAN_MAX` at 24 deg). */
export const LEAN_GAIN = 0.5;

export const leanOf = (angle: number, max: number = LEAN_MAX, gain: number = LEAN_GAIN): number => Math.max(-max, Math.min(max, angle * gain));

/** One step of an exponential follow toward `next`: `dtMs` since the last step, `tauMs` the time to cover 63 % of the way. */
export function smooth(prev: number, next: number, dtMs: number, tauMs: number): number {
  if (!(dtMs > 0) || !(tauMs > 0)) return dtMs > 0 ? next : prev;
  return prev + (next - prev) * (1 - Math.exp(-dtMs / tauMs));
}

// --- the arcs --------------------------------------------------------------------------------------------------------------

/**
 * A circle the arrow runs on, in drawing units: its middle, the angle of the middle of the arc (screen angles, 0 = right, 90 =
 * down), the half sweep at full strength, and `fwd`, the way along the circle (+1 = increasing angle = clockwise on the screen) for a
 * positive rate.
 */
export interface ArcSpec {
  cx: number;
  cy: number;
  r: number;
  mid: number;
  half: number;
  fwd: 1 | -1;
}

/**
 * Where the three arrows are. They all point the way the top of the pad goes: yaw on an arc above the touchpad (left at + yaw: the
 * far edge moves left), roll on an arc under the grips (right at + roll), pitch on both grips (up, toward the front, at + pitch).
 */
export const ARCS: Record<Axis, readonly ArcSpec[]> = {
  yaw: [{ cx: 200, cy: 58, r: 52, mid: -90, half: 40, fwd: -1 }],
  pitch: [
    { cx: 300, cy: 185, r: 52, mid: 0, half: 40, fwd: -1 },
    { cx: 100, cy: 185, r: 52, mid: 180, half: 40, fwd: 1 },
  ],
  roll: [{ cx: 200, cy: 196, r: 64, mid: 90, half: 36, fwd: -1 }],
};

/** Where the arrow label goes: inside the arc, on its middle. */
export const LABELS: Record<Axis, readonly [number, number, string]> = {
  yaw: [200, 38, "YAW"],
  pitch: [326, 185, "PITCH"],
  roll: [200, 234, "ROLL"],
};

const n1 = (v: number): string => String(Math.round(v * 10) / 10);

const point = (s: ArcSpec, deg: number): [number, number] => [s.cx + s.r * Math.cos((deg * Math.PI) / 180), s.cy + s.r * Math.sin((deg * Math.PI) / 180)];

/** The whole run of an arc at full strength, as a path: the dotted track the arrow runs on. */
export function arcTrack(s: ArcSpec): string {
  const [x0, y0] = point(s, s.mid - s.half);
  const [x1, y1] = point(s, s.mid + s.half);
  return `M${n1(x0)} ${n1(y0)}A${s.r} ${s.r} 0 0 1 ${n1(x1)} ${n1(y1)}`;
}

/** Shortest arrow, in degrees of arc each side of the middle. */
const MIN_HALF = 14;

/**
 * An arrow on its arc: the line and the head as two path strings. `dir` is the way along the circle (see `ArcSpec.fwd`), `level` (0..1)
 * the strength: the arc is longer with it. The head sits at the end the arrow points to, its tip a little past it.
 */
export function arcArrow(s: ArcSpec, dir: 1 | -1, level: number, headLen = 9): { line: string; head: string } {
  const half = MIN_HALF + (s.half - MIN_HALF) * Math.max(0, Math.min(1, level));
  const [tail, end] = dir > 0 ? [s.mid - half, s.mid + half] : [s.mid + half, s.mid - half];
  const [x0, y0] = point(s, tail);
  const [x1, y1] = point(s, end);
  const a = (end * Math.PI) / 180;
  // the direction of travel at the head, and across it
  const tx = -Math.sin(a) * dir;
  const ty = Math.cos(a) * dir;
  const nx = Math.cos(a);
  const ny = Math.sin(a);
  const w = headLen * 0.55;
  const tip = [x1 + tx * headLen * 0.55, y1 + ty * headLen * 0.55];
  const bx = x1 - tx * headLen * 0.45;
  const by = y1 - ty * headLen * 0.45;
  return {
    line: `M${n1(x0)} ${n1(y0)}A${s.r} ${s.r} 0 0 ${dir > 0 ? 1 : 0} ${n1(x1)} ${n1(y1)}`,
    head: `M${n1(tip[0])} ${n1(tip[1])}L${n1(bx + nx * w)} ${n1(by + ny * w)}L${n1(bx - nx * w)} ${n1(by - ny * w)}Z`,
  };
}

// --- the readout -----------------------------------------------------------------------------------------------------------

/** The glyph of the way a rate goes: the same way as its arrow on the drawing. */
export const DIR_GLYPH: Record<Axis, readonly [string, string]> = {
  yaw: ["←", "→"], // left, right
  pitch: ["↑", "↓"], // forward, back
  roll: ["→", "←"], // right, left
};

/** One axis of the readout: the way (a glyph, nothing inside the dead band) and the speed, rounded, in deg/s. */
export function rateText(axis: Axis, dps: number): { glyph: string; value: string } {
  const dir = arrowDir(dps);
  const glyph = dir === 0 ? "" : DIR_GLYPH[axis][dps > 0 ? 0 : 1];
  return { glyph, value: String(Math.round(Math.abs(dps))) };
}
