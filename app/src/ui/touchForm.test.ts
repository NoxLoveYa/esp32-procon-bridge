import assert from "node:assert/strict";
import type { TouchCfg, TouchCurve } from "../api";
import { validateSetting } from "./settingsForm";
import {
  SENSITIVITY_SLIDER,
  curveProblem,
  defaultTouchpad,
  sensitivityFromSlider,
  shown,
  sliderFromSensitivity,
  validateTouchSetting,
  validateTouchpad,
} from "./touchForm";

/**
 * The checks of the touchpad settings against the sentences and ranges of `TouchCfg::validate` (bridge-core/src/touch.rs and its
 * tests in settings.rs): same range, same first problem, same words.
 */

const with_ = (over: Partial<TouchCfg>): TouchCfg => ({ ...defaultTouchpad(), ...over });
const err = (over: Partial<TouchCfg>) => validateTouchpad(with_(over));
const customOf = (points: [number, number][]): TouchCurve => ({ kind: "custom", points });

// the defaults of design section 6.4
assert.deepEqual(defaultTouchpad(), {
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
  curve: { kind: "power", exponent: 1.5 },
});
assert.equal(validateTouchpad(defaultTouchpad()), null);
assert.notEqual(defaultTouchpad().curve, defaultTouchpad().curve, "each call has its own curve object");

// --- the sentences of Rust ---------------------------------------------------------------------------------------------------------------
assert.equal(err({ sensitivity: 12 }), "touchpad.sensitivity must be 0.1..10, got 12");
assert.equal(err({ sensitivity: 0.05 }), "touchpad.sensitivity must be 0.1..10, got 0.05");
assert.equal(err({ deadzone: 0.6 }), "touchpad.deadzone must be 0..0.5, got 0.6");
assert.equal(err({ deadzone: -0.1 }), "touchpad.deadzone must be 0..0.5, got -0.1");
assert.equal(err({ max_deflection: 0 }), "touchpad.max_deflection must be 0.1..1, got 0");
assert.equal(err({ max_deflection: 1.5 }), "touchpad.max_deflection must be 0.1..1, got 1.5");
assert.equal(err({ smoothing_ms: 201 }), "touchpad.smoothing_ms must be 0..200, got 201");
assert.equal(err({ release_ms: 1001 }), "touchpad.release_ms must be 0..1000, got 1001");
assert.equal(err({ curve: { kind: "power", exponent: 6 } }), "touchpad.curve: power exponent must be 0.2..5, got 6");
assert.equal(err({ curve: { kind: "s_curve", steepness: 0.5 } }), "touchpad.curve: s_curve steepness must be 1..6, got 0.5");
// the first problem wins, in Rust's order
assert.equal(err({ sensitivity: 12, deadzone: 0.9, release_ms: 5000 }), "touchpad.sensitivity must be 0.1..10, got 12");
assert.equal(err({ release_ms: 5000, curve: { kind: "power", exponent: 6 } }), "touchpad.release_ms must be 0..1000, got 5000");

// --- the edges are fine ---------------------------------------------------------------------------------------------------------------------
for (const over of [
  { sensitivity: 0.1 }, { sensitivity: 10 }, { deadzone: 0 }, { deadzone: 0.5 }, { max_deflection: 0.1 }, { max_deflection: 1 },
  { smoothing_ms: 0 }, { smoothing_ms: 200 }, { release_ms: 0 }, { release_ms: 1000 },
  { curve: { kind: "power", exponent: 0.2 } }, { curve: { kind: "power", exponent: 5 } },
  { curve: { kind: "s_curve", steepness: 1 } }, { curve: { kind: "s_curve", steepness: 6 } }, { curve: { kind: "linear" } },
] as Partial<TouchCfg>[]) assert.equal(err(over), null, JSON.stringify(over));

// --- not a number ------------------------------------------------------------------------------------------------------------------------------
for (const bad of [Number.NaN, Infinity, -Infinity]) {
  assert.ok(err({ sensitivity: bad }), `sensitivity ${bad}`);
  assert.ok(err({ deadzone: bad }), `deadzone ${bad}`);
  assert.ok(err({ max_deflection: bad }), `max_deflection ${bad}`);
  assert.ok(err({ curve: { kind: "power", exponent: bad } }), `exponent ${bad}`);
  assert.ok(err({ curve: { kind: "s_curve", steepness: bad } }), `steepness ${bad}`);
}
assert.match(err({ sensitivity: Number.NaN }) ?? "", /NaN/);
assert.equal(err({ sensitivity: Infinity }), "touchpad.sensitivity must be 0.1..10, got inf");
assert.equal(shown(-Infinity), "-inf");
assert.ok(err({ smoothing_ms: 1.5 }), "a fraction of a millisecond is not a u16");
assert.ok(err({ smoothing_ms: -1 }));
assert.ok(err({ sensitivity: "5" as unknown as number }), "a string is not a number");

// --- the custom curve rules, in Rust's order -----------------------------------------------------------------------------------------------
const custom = (points: [number, number][]) => err({ curve: customOf(points) });
assert.equal(custom([[0, 0], [1, 1]]), null);
assert.equal(custom([[0, 0.2], [1, 0.2]]), null, "flat is non-decreasing");
assert.equal(custom([[0, 0], [0.2, 0.5], [0.5, 0.5], [0.7, 0.9], [1, 1]]), null);
const eight: [number, number][] = Array.from({ length: 8 }, (_, i) => [i / 7, i / 7]);
eight[7] = [1, 1];
assert.equal(custom(eight), null, "eight points");
assert.equal(custom([[0.1, 0], [1, 1]]), "touchpad.curve: custom points must start at x=0 and end at x=1");
assert.equal(custom([[0, 0], [0.9, 1]]), "touchpad.curve: custom points must start at x=0 and end at x=1");
assert.equal(custom([[0, 0]]), "touchpad.curve: custom needs 2..8 points, got 1");
assert.equal(custom([]), "touchpad.curve: custom needs 2..8 points, got 0");
assert.equal(custom([...eight, [1, 1]]), "touchpad.curve: custom needs 2..8 points, got 9");
assert.equal(custom([[0, 0], [0.5, 0.5], [0.5, 0.6], [1, 1]]), "touchpad.curve: custom point x values must strictly increase");
assert.equal(custom([[0, 0], [0.6, 0.5], [0.5, 0.6], [1, 1]]), "touchpad.curve: custom point x values must strictly increase");
assert.equal(custom([[0, 0], [0.5, 0.8], [0.7, 0.6], [1, 1]]), "touchpad.curve: custom point y values must not decrease");
assert.equal(custom([[0, 0], [0.5, 1.2], [1, 1]]), "touchpad.curve: custom points must be inside 0..1");
assert.equal(custom([[0, -0.1], [1, 1]]), "touchpad.curve: custom points must be inside 0..1");
assert.equal(custom([[0, 0], [Number.NaN, 0.5], [1, 1]]), "touchpad.curve: custom points must be finite numbers");
assert.equal(curveProblem({ kind: "bezier" } as unknown as TouchCurve), "the curve must be linear, power, s_curve or custom");

// --- the words that are the page's own: the enums and the switch -----------------------------------------------------------------------------------
assert.equal(err({ mode: "sideways" as TouchCfg["mode"] }), 'touchpad.mode must be default or joystick, got "sideways"');
assert.equal(err({ stick: "up" as TouchCfg["stick"] }), 'touchpad.stick must be left or right, got "up"');
assert.equal(err({ combine: "mix" as TouchCfg["combine"] }), 'touchpad.combine must be add or max, got "mix"');
assert.equal(err({ click: "tap" as TouchCfg["click"] }), 'touchpad.click must be capture or stick or none, got "tap"');
assert.equal(err({ invert_y: 1 as unknown as boolean }), "touchpad.invert_y must be true or false, got 1");

// --- one edit by its path: the store calls this before it sends anything -----------------------------------------------------------------------------
const edit = validateTouchSetting;
assert.equal(edit("mapping.touchpad.sensitivity", 12), "touchpad.sensitivity must be 0.1..10, got 12");
assert.equal(edit("mapping.touchpad.sensitivity", 3), null);
assert.equal(edit("mapping.touchpad.deadzone", 0.6), "touchpad.deadzone must be 0..0.5, got 0.6");
assert.equal(edit("mapping.touchpad.max_deflection", 0.05), "touchpad.max_deflection must be 0.1..1, got 0.05");
assert.equal(edit("mapping.touchpad.smoothing_ms", 250), "touchpad.smoothing_ms must be 0..200, got 250");
assert.equal(edit("mapping.touchpad.smoothing_ms", 12.5), "touchpad.smoothing_ms must be 0..200, got 12.5");
assert.equal(edit("mapping.touchpad.release_ms", 1000), null);
assert.equal(edit("mapping.touchpad.mode", "joystick"), null);
assert.ok(edit("mapping.touchpad.mode", "x"));
assert.equal(edit("mapping.touchpad.stick", "left"), null);
assert.equal(edit("mapping.touchpad.combine", "max"), null);
assert.equal(edit("mapping.touchpad.click", "none"), null);
assert.equal(edit("mapping.touchpad.invert_y", true), null);
assert.ok(edit("mapping.touchpad.invert_y", "yes"));
assert.equal(edit("mapping.touchpad.curve", { kind: "linear" }), null);
assert.equal(edit("mapping.touchpad.curve", { kind: "power", exponent: 9 }), "touchpad.curve: power exponent must be 0.2..5, got 9");
assert.equal(edit("mapping.touchpad", defaultTouchpad()), null, "the whole card, for Reset");
assert.equal(edit("mapping.touchpad", { ...defaultTouchpad(), release_ms: 5000 }), "touchpad.release_ms must be 0..1000, got 5000");
assert.equal(edit("mapping.layout", "x"), null, "not a touchpad path: not its business");
// and the form's validator routes them
assert.equal(validateSetting("mapping.touchpad.sensitivity", 12, []), "touchpad.sensitivity must be 0.1..10, got 12");
assert.equal(validateSetting("mapping.touchpad.deadzone", 0.2, []), null);
assert.equal(validateSetting("mapping.touchpad", defaultTouchpad(), []), null);

// --- the sensitivity slider is logarithmic: 0.1 .. 10 ------------------------------------------------------------------------------------------------
assert.equal(sensitivityFromSlider(SENSITIVITY_SLIDER.min), 0.1);
assert.equal(sensitivityFromSlider(0), 1);
assert.equal(sensitivityFromSlider(SENSITIVITY_SLIDER.max), 10);
assert.equal(sensitivityFromSlider(0.5), 3.16, "two decimals");
assert.equal(sliderFromSensitivity(1), 0);
assert.equal(sliderFromSensitivity(0.1), -1);
assert.equal(sliderFromSensitivity(100), 1, "clamped to the slider");
assert.equal(sliderFromSensitivity(0), -1);
for (let s = -100; s <= 100; s++) {
  const v = sensitivityFromSlider(s / 100);
  assert.equal(validateTouchSetting("mapping.touchpad.sensitivity", v), null, `slider ${s / 100} gives ${v}`);
  assert.equal(sensitivityFromSlider(sliderFromSensitivity(v)), v, `the slider can show ${v} and gives it back`);
}

console.log("touchForm: ok");
