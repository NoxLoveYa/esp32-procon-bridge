import assert from "node:assert/strict";
import type { LogLine } from "../api";
import { atBottom, countText, filterLines, lineText, linesText, lineTone } from "./log";

const at = (h: number, m: number, s: number, ms = 0) => new Date(2026, 11, 1, h, m, s, ms).getTime();
const lines: LogLine[] = [
  { t: at(12, 30, 1, 250), source: "app", text: "bridge: start" },
  { t: at(12, 30, 1, 900), source: "esp32", text: "procon-bridge 0.4.0 boot, reset reason 1" },
  { t: at(12, 30, 2), source: "esp32", text: "cfg gap=12" },
  { t: at(12, 30, 3), source: "app", text: "COM5: no STATUS within 10 s" },
];

assert.equal(filterLines(lines, "all").length, 4);
assert.deepEqual(filterLines(lines, "esp32").map((l) => l.text), ["procon-bridge 0.4.0 boot, reset reason 1", "cfg gap=12"]);
assert.deepEqual(filterLines(lines, "app").map((l) => l.text), ["bridge: start", "COM5: no STATUS within 10 s"]);
assert.deepEqual(filterLines([], "esp32"), []);
assert.equal(filterLines(lines, "all"), lines, "no filter keeps the list as it is");

assert.equal(lineText(lines[0]), "12:30:01.250 [app] bridge: start");
assert.equal(lineText(lines[1]), "12:30:01.900 [esp32] procon-bridge 0.4.0 boot, reset reason 1");
assert.equal(linesText(lines.slice(0, 2)), "12:30:01.250 [app] bridge: start\n12:30:01.900 [esp32] procon-bridge 0.4.0 boot, reset reason 1");
assert.equal(linesText([]), "");

for (const text of ["write FAILS 3", "HID read failed", "refused 4", "cfg gap rejected", "link lost", "COM5 is busy", "timeout waiting", "error 5", "no STATUS within 10 s"]) {
  assert.equal(lineTone({ t: 0, source: "app", text }), "warn", `${text} is a warning`);
}
for (const text of ["bridge: start", "cfg gap=12", "priority: mmcss-games-high", "refusedx", "lostandfound"]) {
  assert.equal(lineTone({ t: 0, source: "app", text }), "", `${text} is plain`);
}

assert.equal(countText(0, 0), "0 lines");
assert.equal(countText(1, 1), "1 line");
assert.equal(countText(5, 5), "5 lines");
assert.equal(countText(2, 120), "2 of 120 lines");
assert.equal(countText(1, 1), "1 line");

assert.equal(atBottom(900, 100, 1000), true, "exactly at the end");
assert.equal(atBottom(880, 100, 1000), true, "within the slack");
assert.equal(atBottom(500, 100, 1000), false, "scrolled up to read");
assert.equal(atBottom(0, 100, 100), true, "content that fits is always at its end");
assert.equal(atBottom(0, 100, 130, 40), true, "a wider slack");
console.log("log ok");
