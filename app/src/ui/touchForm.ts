import type { TouchCfg, TouchCurve } from "../api";
import { DEFAULT_CURVE, MAX_POINTS } from "./touchCurve";

/**
 * Checks of the touchpad settings that mirror `TouchCfg::validate` in `bridge-core/src/touch.rs`: the same ranges, the same order
 * of checks and the same sentences (`touchpad.sensitivity must be 0.1..10, got 12`), so a value is refused here exactly when
 * Rust would refuse it, and the person reads the same words. Rust checks again (`set_settings`) and its answer wins.
 */

export const SENSITIVITY_MIN = 0.1;
export const SENSITIVITY_MAX = 10;
export const DEADZONE_MAX = 0.5;
export const MAX_DEFLECTION_MIN = 0.1;
export const MAX_DEFLECTION_MAX = 1;
export const SMOOTHING_MAX_MS = 200;
export const RELEASE_MAX_MS = 1000;
export const EXPONENT_MIN = 0.2;
export const EXPONENT_MAX = 5;
export const STEEPNESS_MIN = 1;
export const STEEPNESS_MAX = 6;

/** `mapping.touchpad` as a new install has it (`TouchCfg::default()`). */
export const defaultTouchpad = (): TouchCfg => ({
  mode: "default",
  stick: "right",
  sensitivity: 1,
  deadzone: 0.05,
  max_deflection: 1,
  smoothing_ms: 20,
  release_ms: 40,
  combine: "add",
  invert_y: false,
  click: "capture",
  curve: { ...DEFAULT_CURVE },
});

/** A number as Rust's `{}` prints it: `12`, `0.07`, `NaN`, `inf`. */
export function shown(v: unknown): string {
  if (typeof v === "number") {
    if (Number.isNaN(v)) return "NaN";
    if (v === Infinity) return "inf";
    if (v === -Infinity) return "-inf";
    return String(v);
  }
  return typeof v === "string" ? JSON.stringify(v) : String(v);
}

const inRange = (v: unknown, lo: number, hi: number): v is number => typeof v === "number" && Number.isFinite(v) && v >= lo && v <= hi;

const range = (name: string, v: unknown, lo: number, hi: number, text: string): string | null =>
  inRange(v, lo, hi) ? null : `touchpad.${name} must be ${text}, got ${shown(v)}`;

const whole = (name: string, v: unknown, hi: number): string | null =>
  typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= hi ? null : `touchpad.${name} must be 0..${hi}, got ${shown(v)}`;

/** The sentence of what is wrong with a curve (no prefix), or null. The order of the checks is Rust's. */
export function curveProblem(c: TouchCurve): string | null {
  switch (c?.kind) {
    case "linear":
      return null;
    case "power":
      return inRange(c.exponent, EXPONENT_MIN, EXPONENT_MAX) ? null : `power exponent must be 0.2..5, got ${shown(c.exponent)}`;
    case "s_curve":
      return inRange(c.steepness, STEEPNESS_MIN, STEEPNESS_MAX) ? null : `s_curve steepness must be 1..6, got ${shown(c.steepness)}`;
    case "custom": {
      const p = c.points;
      if (!Array.isArray(p) || p.some((q) => !Array.isArray(q) || q.length !== 2)) return "custom points must be a list of [x, y] pairs";
      if (p.some(([x, y]) => typeof x !== "number" || typeof y !== "number" || !Number.isFinite(x) || !Number.isFinite(y))) return "custom points must be finite numbers";
      if (p.some(([x, y]) => x < 0 || x > 1 || y < 0 || y > 1)) return "custom points must be inside 0..1";
      if (p.length < 2 || p.length > MAX_POINTS) return `custom needs 2..${MAX_POINTS} points, got ${p.length}`;
      if (p[0][0] !== 0 || p[p.length - 1][0] !== 1) return "custom points must start at x=0 and end at x=1";
      if (p.some((q, i) => i > 0 && q[0] <= p[i - 1][0])) return "custom point x values must strictly increase";
      if (p.some((q, i) => i > 0 && q[1] < p[i - 1][1])) return "custom point y values must not decrease";
      return null;
    }
    default:
      return "the curve must be linear, power, s_curve or custom";
  }
}

/** The whole `mapping.touchpad`: the first problem as one sentence, in Rust's order, or null. */
export function validateTouchpad(t: TouchCfg): string | null {
  return (
    range("sensitivity", t.sensitivity, SENSITIVITY_MIN, SENSITIVITY_MAX, "0.1..10") ??
    range("deadzone", t.deadzone, 0, DEADZONE_MAX, "0..0.5") ??
    range("max_deflection", t.max_deflection, MAX_DEFLECTION_MIN, MAX_DEFLECTION_MAX, "0.1..1") ??
    whole("smoothing_ms", t.smoothing_ms, SMOOTHING_MAX_MS) ??
    whole("release_ms", t.release_ms, RELEASE_MAX_MS) ??
    prefixed(curveProblem(t.curve)) ??
    oneOf("mode", t.mode, ["default", "joystick"]) ??
    oneOf("stick", t.stick, ["left", "right"]) ??
    oneOf("combine", t.combine, ["add", "max"]) ??
    oneOf("click", t.click, ["capture", "stick", "none"]) ??
    (typeof t.invert_y === "boolean" ? null : `touchpad.invert_y must be true or false, got ${shown(t.invert_y)}`)
  );
}

const prefixed = (problem: string | null): string | null => (problem === null ? null : `touchpad.curve: ${problem}`);

const oneOf = (name: string, v: unknown, options: string[]): string | null =>
  typeof v === "string" && options.includes(v) ? null : `touchpad.${name} must be ${options.join(" or ")}, got ${shown(v)}`;

/** Checks one edit of `mapping.touchpad.<field>` (or of the whole `mapping.touchpad`); null when the value is fine or the path is not a touchpad path. */
export function validateTouchSetting(path: string, value: unknown): string | null {
  switch (path) {
    case "mapping.touchpad":
      return typeof value === "object" && value !== null ? validateTouchpad(value as TouchCfg) : "touchpad must be an object";
    case "mapping.touchpad.mode":
      return oneOf("mode", value, ["default", "joystick"]);
    case "mapping.touchpad.stick":
      return oneOf("stick", value, ["left", "right"]);
    case "mapping.touchpad.sensitivity":
      return range("sensitivity", value, SENSITIVITY_MIN, SENSITIVITY_MAX, "0.1..10");
    case "mapping.touchpad.deadzone":
      return range("deadzone", value, 0, DEADZONE_MAX, "0..0.5");
    case "mapping.touchpad.max_deflection":
      return range("max_deflection", value, MAX_DEFLECTION_MIN, MAX_DEFLECTION_MAX, "0.1..1");
    case "mapping.touchpad.smoothing_ms":
      return whole("smoothing_ms", value, SMOOTHING_MAX_MS);
    case "mapping.touchpad.release_ms":
      return whole("release_ms", value, RELEASE_MAX_MS);
    case "mapping.touchpad.combine":
      return oneOf("combine", value, ["add", "max"]);
    case "mapping.touchpad.invert_y":
      return typeof value === "boolean" ? null : `touchpad.invert_y must be true or false, got ${shown(value)}`;
    case "mapping.touchpad.click":
      return oneOf("click", value, ["capture", "stick", "none"]);
    case "mapping.touchpad.curve":
      return prefixed(curveProblem(value as TouchCurve));
    default:
      return null;
  }
}

// --- the sensitivity slider is logarithmic: 0.1 to 10 in equal steps of ratio -----------------------------------------------------

export const SENSITIVITY_SLIDER = { min: -1, max: 1, step: 0.01 } as const;

/** The sensitivity at a slider position (a power of ten), to two decimals. */
export const sensitivityFromSlider = (s: number): number => Math.min(SENSITIVITY_MAX, Math.max(SENSITIVITY_MIN, Math.round(Math.pow(10, s) * 100) / 100));

/** The slider position of a sensitivity. */
export const sliderFromSensitivity = (v: number): number => Math.log10(Math.min(SENSITIVITY_MAX, Math.max(SENSITIVITY_MIN, v)));
