import assert from "node:assert/strict";
import { diffHex, dps, g3, hexBytes, ms, num, vidpid } from "./format";

assert.deepEqual(hexBytes("01ff7a"), ["01", "ff", "7a"]);
assert.deepEqual(hexBytes(""), []);
assert.deepEqual(diffHex(null, "0102"), [false, false], "the first report has nothing to differ from");
assert.deepEqual(diffHex("0102", "0103"), [false, true]);
assert.deepEqual(diffHex("0102", "010203"), [false, false, true], "a longer report: the extra byte is new");

assert.equal(vidpid(0x054c, 0x0ce6), "054C:0CE6");
assert.equal(vidpid(0x1b1c, 0x3a29), "1B1C:3A29");
assert.equal(vidpid(0x10c4, 0xea60), "10C4:EA60");

assert.equal(num(2.7149), "2.71");
assert.equal(num(null), "n/a");
assert.equal(num(NaN), "n/a");
assert.equal(ms(1.18), "1.18 ms");
assert.equal(ms(null), "n/a");
assert.equal(dps(0), "0.0", "zero has no sign");
assert.equal(dps(-0.01), "0.0", "a tiny negative is not -0.0");
assert.equal(dps(12.34), "+12.3");
assert.equal(dps(-250), "-250.0");
assert.equal(g3(0.98584), "+0.986");
assert.equal(g3(-0.168), "-0.168");

console.log("format ok");
