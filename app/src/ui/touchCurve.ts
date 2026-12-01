import type { TouchCfg, TouchCurve } from "../api";

/**
 * The maths of the touchpad joystick's response curve, with no React in it (docs/V2-DESIGN.md sections 6.2 and 6.5). `curveAt`
 * is the same function as `bridge-core::touch::curve`: `ui/touch_curve.fixture.json`, written by a Rust test, holds what Rust
 * computes and `touchCurve.test.ts` checks this file against it. The rest edits the points of a custom curve so that every
 * result passes the strict check of `touchForm.ts` (the editor can never send a curve Rust would refuse).
 */

/** Pad widths per second that give full deflection at sensitivity 1, linear curve, no deadzone (`touch::V_REF`). */
export const V_REF = 1.5;
/** Pad size in pad units: both pads are 1920 wide; the DualShock 4 is 942 high. */
export const PAD_W = 1920;
export const PAD_H = 1080;
export const PAD_H_DS4 = 942;

export const MAX_POINTS = 8;
/** The least distance between two neighbouring custom points on the input axis. */
export const MIN_GAP = 0.01;
export const DEFAULT_EXPONENT = 1.5;
export const DEFAULT_STEEPNESS = 2;
export const DEFAULT_CURVE: TouchCurve = { kind: "power", exponent: DEFAULT_EXPONENT };

export type CurveKind = TouchCurve["kind"];
export const CURVE_KINDS: { value: CurveKind; label: string }[] = [
  { value: "linear", label: "Linear" },
  { value: "power", label: "Power" },
  { value: "s_curve", label: "S-curve" },
  { value: "custom", label: "Custom" },
];

export type Point = [number, number];
type Points = readonly (readonly [number, number])[];

// --- the curve ------------------------------------------------------------------------------------------------------------

function interpolate(p: Points, m: number): number {
  const first = p[0];
  if (!first) return m;
  if (m <= first[0]) return first[1];
  for (let i = 0; i + 1 < p.length; i++) {
    const [x0, y0] = p[i];
    const [x1, y1] = p[i + 1];
    if (m <= x1) {
      const dx = x1 - x0;
      return dx <= 0 ? y1 : y0 + ((y1 - y0) * (m - x0)) / dx;
    }
  }
  return p[p.length - 1][1];
}

/** The response at the normalised speed `m` (clamped to 0..1): 0..1. A curve that fails the strict check still gives a finite number. */
export function curveAt(c: TouchCurve, m: number): number {
  const x = Number.isNaN(m) ? 0 : Math.min(1, Math.max(0, m));
  let v: number;
  switch (c.kind) {
    case "linear":
      v = x;
      break;
    case "power":
      v = x <= 0 ? 0 : Math.pow(x, c.exponent);
      break;
    case "s_curve": {
      if (x <= 0) v = 0;
      else if (x >= 1) v = 1;
      else {
        const a = Math.pow(x, c.steepness);
        const b = Math.pow(1 - x, c.steepness);
        v = a / (a + b);
      }
      break;
    }
    case "custom":
      v = interpolate(c.points, x);
      break;
  }
  return Number.isNaN(v) ? 0 : Math.min(1, Math.max(0, v));
}

// --- speed, deadzone and the whole response ---------------------------------------------------------------------------------

/** The speed as a fraction of the full-scale speed at this sensitivity (before the deadzone; 1 = full deflection on a linear curve). */
export const inputOf = (speed: number, sensitivity: number): number => (speed * sensitivity) / V_REF;

/** The curve's input: the normalised speed `n` with the deadzone cut off and the rest stretched back to 0..1. */
export const speedToM = (n: number, deadzone: number): number => (n <= deadzone ? 0 : Math.min((n - deadzone) / (1 - deadzone), 1));

/** The inverse of `speedToM` for `m` in 0..1: where on the speed axis the curve's input `m` sits. */
export const mToSpeed = (m: number, deadzone: number): number => deadzone + m * (1 - deadzone);

type Response = Pick<TouchCfg, "curve" | "deadzone" | "max_deflection">;

/** The stick deflection the touchpad adds at the normalised speed `n`: deadzone, curve, then max deflection (0..max_deflection). */
export const responseAt = (cfg: Response, n: number): number => curveAt(cfg.curve, speedToM(n, cfg.deadzone)) * cfg.max_deflection;

// --- the kinds ------------------------------------------------------------------------------------------------------------

const round3 = (v: number): number => Math.round(v * 1000) / 1000;

/**
 * The curve of another kind to switch to. A kind keeps its parameter when `prev` was of that kind, else it takes the default; a
 * custom curve starts as five points along the old curve, so the shape on screen does not jump.
 */
export function curveOfKind(kind: CurveKind, prev: TouchCurve): TouchCurve {
  if (prev.kind === kind) return prev;
  switch (kind) {
    case "linear":
      return { kind };
    case "power":
      return { kind, exponent: DEFAULT_EXPONENT };
    case "s_curve":
      return { kind, steepness: DEFAULT_STEEPNESS };
    case "custom":
      return { kind, points: [0, 0.25, 0.5, 0.75, 1].map((x): Point => [x, round3(curveAt(prev, x))]) };
  }
}

// --- editing the points of a custom curve ---------------------------------------------------------------------------------------

const clamp = (v: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, v));

/** The curve with point `i` replaced; every other point as it was. */
const replaced = (points: Points, i: number, p: Point): Point[] => points.map((q, j): Point => (j === i ? p : [q[0], q[1]]));

/**
 * Moves point `i` to (x, y), kept inside what a valid curve allows: the end points keep x = 0 and x = 1, an inner point stays at
 * least `MIN_GAP` from its neighbours, y stays between its neighbours' y (the curve never goes down) and inside 0..1. Values are
 * rounded to thousandths.
 */
export function movePoint(points: Points, i: number, x: number, y: number): Point[] {
  const last = points.length - 1;
  if (i < 0 || i > last) return points.map((p): Point => [p[0], p[1]]);
  const cur = points[i];
  let nx = cur[0];
  if (i > 0 && i < last) {
    const lo = points[i - 1][0] + MIN_GAP;
    const hi = points[i + 1][0] - MIN_GAP;
    if (lo <= hi) nx = clamp(x, lo, hi);
  }
  const ny = clamp(y, i > 0 ? points[i - 1][1] : 0, i < last ? points[i + 1][1] : 1);
  return replaced(points, i, [round3(nx), round3(ny)]);
}

/** A new point at (x, y) between its neighbours, or the same points when there is no room (8 points, or less than `MIN_GAP` from a neighbour). */
export function addPoint(points: Points, x: number, y: number): Point[] {
  const same = points.map((p): Point => [p[0], p[1]]);
  if (points.length >= MAX_POINTS) return same;
  const j = points.findIndex((p, k) => k + 1 < points.length && p[0] < x && x < points[k + 1][0]);
  if (j < 0) return same;
  const [a, b] = [points[j], points[j + 1]];
  if (x - a[0] < MIN_GAP || b[0] - x < MIN_GAP) return same;
  const p: Point = [round3(x), round3(clamp(y, a[1], b[1]))];
  return [...same.slice(0, j + 1), p, ...same.slice(j + 1)];
}

/** A new point halfway between point `i` and the next one, on the line between them (the keyboard's Enter). */
export function addPointAfter(points: Points, i: number): Point[] {
  const next = points[i + 1];
  if (!next || i < 0) return points.map((p): Point => [p[0], p[1]]);
  const a = points[i];
  return addPoint(points, (a[0] + next[0]) / 2, (a[1] + next[1]) / 2);
}

/** The points without point `i`; an end point stays, and so do the last two points. */
export function removePoint(points: Points, i: number): Point[] {
  const same = points.map((p): Point => [p[0], p[1]]);
  if (points.length <= 2 || i <= 0 || i >= points.length - 1) return same;
  return same.filter((_, j) => j !== i);
}

/** `points` with point `i` set to (x, y) exactly as given (no clamping): the numeric table checks the result with the strict check. */
export const withPoint = (points: Points, i: number, x: number, y: number): Point[] => replaced(points, i, [x, y]);
