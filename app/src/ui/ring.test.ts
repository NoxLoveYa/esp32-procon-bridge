import assert from "node:assert/strict";
import { pushRing } from "./ring";

assert.deepEqual(pushRing([], [1], 3), [1], "an empty ring takes the item");
assert.deepEqual(pushRing([1, 2], [3], 3), [1, 2, 3], "below the cap nothing is dropped");
assert.deepEqual(pushRing([1, 2, 3], [4], 3), [2, 3, 4], "at the cap the oldest goes");
assert.deepEqual(pushRing([1, 2, 3], [4, 5], 3), [3, 4, 5], "several items push several out");
assert.deepEqual(pushRing([1, 2, 3], [4, 5, 6, 7], 3), [5, 6, 7], "a batch larger than the cap keeps its newest");
assert.deepEqual(pushRing([1, 2, 3], [], 3), [1, 2, 3], "no items, no change");

const before = [1, 2];
pushRing(before, [3], 5);
assert.deepEqual(before, [1, 2], "the input list is not changed");

let ring: number[] = [];
for (let i = 0; i < 1000; i++) ring = pushRing(ring, [i], 120);
assert.equal(ring.length, 120, "a long run stays at the cap");
assert.equal(ring[0], 880, "and holds the newest 120");
console.log("ring ok");
