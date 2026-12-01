import assert from "node:assert/strict";
import { sparkline } from "./spark";

let s = sparkline([], 60, 100, 20);
assert.deepEqual(s.points, [], "no values, no points");

s = sparkline([5], 60, 100, 20);
assert.equal(s.points.length, 1);
assert.equal(s.points[0]!.x, 98, "a single value sits at the right edge (newest at the right)");
assert.equal(s.points[0]!.y, 10, "a flat series is in the middle");

s = sparkline([1, 2, 3], 3, 100, 20, 0);
assert.deepEqual(s.points.map((p) => p!.x), [0, 50, 100], "slots spread over the width");
assert.deepEqual(s.points.map((p) => p!.y), [20, 10, 0], "the lowest value is at the bottom, the highest at the top");
assert.deepEqual([s.min, s.max], [1, 3]);

s = sparkline([1, null, 3], 3, 100, 20, 0);
assert.equal(s.points[1], null, "a missing value breaks the line");
assert.deepEqual([s.min, s.max], [1, 3], "and does not count for the range");

s = sparkline([NaN, 2], 2, 10, 10, 0);
assert.equal(s.points[0], null, "NaN is missing too");

s = sparkline([2], 1, 10, 10, 0);
assert.equal(s.points[0]!.x, 0, "one slot: no division by zero");
console.log("spark ok");
