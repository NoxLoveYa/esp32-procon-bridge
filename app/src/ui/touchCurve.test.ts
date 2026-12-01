import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { TouchCurve } from "../api";
import {
  CURVE_KINDS,
  DEFAULT_CURVE,
  MAX_POINTS,
  MIN_GAP,
  addPoint,
  addPointAfter,
  curveAt,
  curveOfKind,
  inputOf,
  mToSpeed,
  movePoint,
  removePoint,
  responseAt,
  speedToM,
  withPoint,
  type Point,
} from "./touchCurve";
import { curveProblem } from "./touchForm";

const near = (a: number, b: number, tol = 1e-9, why = "") => assert.ok(Math.abs(a - b) <= tol, `${why} ${a} vs ${b}`);

// --- the curve against what Rust computes ----------------------------------------------------------------------------------------
// `touch_curve.fixture.json` is written by `cargo test -p bridge-core --test touch -- --ignored --exact write_curve_fixture`; the
// parameters in it are binary-exact, so both languages evaluate the same numbers.
const fixture = JSON.parse(readFileSync(join(process.cwd(), "src/ui/touch_curve.fixture.json"), "utf8")) as {
  curves: { name: string; curve: TouchCurve; samples: number[] }[];
};
assert.ok(fixture.curves.length >= 14, `the fixture has the curves of every kind (${fixture.curves.length})`);
const kinds = new Set(fixture.curves.map((c) => c.curve.kind));
assert.deepEqual([...kinds].sort(), ["custom", "linear", "power", "s_curve"], "every kind is in the fixture");
let compared = 0;
for (const { name, curve, samples } of fixture.curves) {
  assert.equal(samples.length, 101, `${name}: 101 samples`);
  assert.equal(curveProblem(curve), null, `${name}: the fixture's curves pass the strict check`);
  samples.forEach((expected, i) => {
    near(curveAt(curve, i / 100), expected, 1e-9, `${name} at m=${i / 100}:`);
    compared++;
  });
}
assert.ok(compared >= 1400);

// --- the design's reference values ---------------------------------------------------------------------------------------------------
near(curveAt({ kind: "power", exponent: 2 }, 0.25), 0.0625);
near(curveAt({ kind: "power", exponent: 2 }, 0.5), 0.25);
near(curveAt({ kind: "s_curve", steepness: 2 }, 0.25), 0.1);
near(curveAt({ kind: "s_curve", steepness: 2 }, 0.5), 0.5);
for (const c of [{ kind: "linear" }, { kind: "power", exponent: 1.5 }, { kind: "s_curve", steepness: 3 }, { kind: "custom", points: [[0, 0], [1, 1]] }] as TouchCurve[]) {
  assert.equal(curveAt(c, 0), 0, `${c.kind} at 0`);
  assert.equal(curveAt(c, 1), 1, `${c.kind} at 1`);
}
// outside 0..1 and not a number: clamped, finite
assert.equal(curveAt(DEFAULT_CURVE, -3), 0);
assert.equal(curveAt(DEFAULT_CURVE, 7), 1);
assert.equal(curveAt(DEFAULT_CURVE, Number.NaN), 0);
assert.equal(curveAt({ kind: "power", exponent: Number.NaN }, 0.5), 0, "a curve Rust would refuse still gives a finite number");
// custom: piecewise linear, flat parts stay flat
const plateau: TouchCurve = { kind: "custom", points: [[0, 0], [0.25, 0.5], [0.75, 0.5], [1, 1]] };
near(curveAt(plateau, 0.125), 0.25);
near(curveAt(plateau, 0.5), 0.5);
near(curveAt(plateau, 0.875), 0.75);

// --- the speed axis: deadzone, then the curve, then the ceiling -----------------------------------------------------------------------
near(inputOf(1.5, 1), 1);
near(inputOf(0.75, 2), 1);
assert.equal(speedToM(0.05, 0.05), 0, "inside the deadzone");
near(speedToM(0.525, 0.05), 0.5);
assert.equal(speedToM(3, 0.05), 1, "capped at 1");
for (const dz of [0, 0.05, 0.3, 0.5]) for (const m of [0, 0.2, 0.5, 1]) near(speedToM(mToSpeed(m, dz), dz), m, 1e-12, `dz ${dz}`);
const cfg = { curve: { kind: "linear" } as TouchCurve, deadzone: 0.2, max_deflection: 0.6 };
assert.equal(responseAt(cfg, 0.1), 0);
near(responseAt(cfg, 0.6), 0.3, 1e-12, "half way through the live range, at 0.6 of the ceiling");
near(responseAt(cfg, 5), 0.6, 1e-12, "never above the ceiling");

// --- changing the kind keeps the shape of the plot and the parameter of that kind -------------------------------------------------------
assert.deepEqual(CURVE_KINDS.map((k) => k.value), ["linear", "power", "s_curve", "custom"]);
const power3: TouchCurve = { kind: "power", exponent: 3 };
assert.equal(curveOfKind("power", power3), power3, "the same kind is kept as it is");
assert.deepEqual(curveOfKind("linear", power3), { kind: "linear" });
assert.deepEqual(curveOfKind("power", { kind: "linear" }), { kind: "power", exponent: 1.5 });
assert.deepEqual(curveOfKind("s_curve", power3), { kind: "s_curve", steepness: 2 });
const custom = curveOfKind("custom", power3);
assert.equal(custom.kind, "custom");
assert.equal(curveProblem(custom), null, "the new custom curve is valid");
if (custom.kind === "custom") {
  assert.deepEqual(custom.points.map((p) => p[0]), [0, 0.25, 0.5, 0.75, 1]);
  for (const [x, y] of custom.points) near(y, curveAt(power3, x), 0.0006, "the points lie on the old curve");
}
for (const from of [{ kind: "linear" }, { kind: "s_curve", steepness: 6 }, { kind: "power", exponent: 5 }, { kind: "power", exponent: 0.2 }] as TouchCurve[]) {
  assert.equal(curveProblem(curveOfKind("custom", from)), null, `custom from ${from.kind} is valid`);
}

// --- editing points: the result is always a valid curve ----------------------------------------------------------------------------------
const valid = (p: Point[]) => assert.equal(curveProblem({ kind: "custom", points: p }), null, JSON.stringify(p));
const base: Point[] = [[0, 0], [0.25, 0.1], [0.5, 0.5], [0.75, 0.6], [1, 1]];
// an end point moves in y only
assert.deepEqual(movePoint(base, 0, 0.3, 0.05)[0], [0, 0.05]);
assert.deepEqual(movePoint(base, 4, 0.4, 0.95)[4], [1, 0.95]);
// an inner point stays between its neighbours in x (with a gap) and in y (never down)
assert.deepEqual(movePoint(base, 2, 0.9, 0.9)[2], [0.74, 0.6], "right and up are stopped by the neighbours");
assert.deepEqual(movePoint(base, 2, 0, 0)[2], [0.26, 0.1], "left and down too");
assert.deepEqual(movePoint(base, 2, 0.4, 0.333_33)[2], [0.4, 0.333], "rounded to thousandths");
assert.deepEqual(movePoint(base, 2, 0.4, 5)[2], [0.4, 0.6], "inside 0..1 and the next point's y");
for (const [x, y] of [[-5, -5], [5, 5], [0.5, 0.5], [Number.MAX_SAFE_INTEGER, 0]]) for (let i = 0; i < base.length; i++) valid(movePoint(base, i, x, y));
assert.deepEqual(movePoint(base, 9, 0.5, 0.5), base, "no such point: unchanged");
// the input array is never changed
const frozen = Object.freeze(base.map((p) => Object.freeze([...p] as Point)));
movePoint(frozen, 2, 0.4, 0.4);
addPoint(frozen, 0.4, 0.3);
removePoint(frozen, 2);
// adding
const added = addPoint(base, 0.4, 0.3);
assert.equal(added.length, 6);
assert.deepEqual(added[2], [0.4, 0.3]);
valid(added);
assert.deepEqual(addPoint(base, 0.4, 0.99)[2], [0.4, 0.5], "y is kept between its neighbours");
assert.deepEqual(addPoint(base, 0.255, 0.3), base, `closer than ${MIN_GAP} to a neighbour: no room`);
assert.deepEqual(addPoint(base, 0.25, 0.3), base, "on a point: no room");
assert.deepEqual(addPoint(base, 1.2, 0.3), base, "outside the curve");
let many: Point[] = base;
for (let i = 0; i < 10; i++) many = addPoint(many, 0.3 + i * 0.04, 0.5);
assert.ok(many.length <= MAX_POINTS, "never more than 8 points");
valid(many);
const after = addPointAfter(base, 1);
assert.deepEqual(after[2], [0.375, 0.3], "halfway on the line between point 2 and 3");
assert.deepEqual(addPointAfter(base, 4), base, "nothing after the last point");
// removing
assert.equal(removePoint(base, 2).length, 4);
valid(removePoint(base, 2));
assert.deepEqual(removePoint(base, 0), base, "an end point stays");
assert.deepEqual(removePoint(base, 4), base);
assert.deepEqual(removePoint([[0, 0], [1, 1]], 1), [[0, 0], [1, 1]], "two points are the least");
// the table writes numbers as they are; the strict check says what is wrong
assert.deepEqual(withPoint(base, 1, 0.3, 0.2)[1], [0.3, 0.2]);
assert.match(curveProblem({ kind: "custom", points: withPoint(base, 1, 0.6, 0.2) }) ?? "", /strictly increase/);
assert.match(curveProblem({ kind: "custom", points: withPoint(base, 1, 0.3, 0.7) }) ?? "", /must not decrease/);

console.log("touchCurve: ok");
