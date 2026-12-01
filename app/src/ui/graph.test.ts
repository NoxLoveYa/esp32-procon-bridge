import assert from "node:assert/strict";
import type { LatencySecond } from "../api";
import { axisFor, axisOfSeries, gapText, linePoints, niceCeil, oneWayMs, plotOf, refusedBars, seriesOf, slotAt, slotX, sniffMs, valueY } from "./graph";

const second = (t: number, over: Partial<LatencySecond> = {}): LatencySecond => ({
  t,
  pad_rate: 250,
  interval_ms: { mean: 4, sd: 0.1, max: 4.6 },
  pc_ms: { mean: 0.03, max: 0.1 },
  rtt_ms: { mean: 1.2, min: 1.1, max: 1.6 },
  esp: {
    accepted: 250, refused: 2, inputs: 250, wait_avg_us: 1400, wait_max_us: 3800, enq_avg_us: 90, enq_max_us: 260,
    sniff_slots: 0, gap_ms: 8, mode: 0, gyro: 1, allow_sniff: 0, eff_gap_ms: 8,
  },
  bad_writes: 0,
  keepalives: 0,
  est_ms: 2.7,
  ...over,
});

// --- niceCeil ---------------------------------------------------------------------------------------------------------------
assert.equal(niceCeil(0.7), 1);
assert.equal(niceCeil(1), 1, "an exact nice number stays");
assert.equal(niceCeil(1.01), 2);
assert.equal(niceCeil(2.2), 2.5);
assert.equal(niceCeil(3), 5);
assert.equal(niceCeil(5.1), 10);
assert.equal(niceCeil(0.03), 0.05, "small numbers scale down");
assert.equal(niceCeil(0.011), 0.02);
assert.equal(niceCeil(130), 200);
assert.equal(niceCeil(0), 1, "zero, negative and NaN give 1");
assert.equal(niceCeil(-4), 1);
assert.equal(niceCeil(Number.NaN), 1);
assert.equal(niceCeil(0.1 + 0.2), 0.5, "float noise above a nice number does not skip a whole step");
assert.equal(niceCeil(0.3), 0.5);

// --- axisFor ----------------------------------------------------------------------------------------------------------------
let a = axisFor([]);
assert.deepEqual(a, { max: 1, step: 0.25, ticks: [0, 0.25, 0.5, 0.75, 1] }, "no data: the floor, 0 to 1 ms");
a = axisFor([0.03, 0.09, null]);
assert.equal(a.max, 1, "a quiet link keeps the 1 ms floor, it is not stretched over the height");
a = axisFor([4.2, 1.2, 0.03]);
assert.deepEqual(a, { max: 6, step: 2, ticks: [0, 2, 4, 6] }, "4.2 ms gets a 6 ms top in steps of 2");
a = axisFor([7.1]);
assert.deepEqual(a, { max: 8, step: 2, ticks: [0, 2, 4, 6, 8] }, "the top is a whole number of steps above the highest value");
a = axisFor([20]);
assert.equal(a.max, 20);
assert.deepEqual(a.ticks, [0, 5, 10, 15, 20]);
a = axisFor([180]);
assert.equal(a.max, 200, "a congested link: 180 ms");
assert.ok(a.ticks.length <= 6 && a.ticks[0] === 0 && a.ticks[a.ticks.length - 1] === a.max, "ticks run from 0 to the top");
a = axisFor([2], 0.1);
assert.equal(a.max, 2, "a different floor");
a = axisFor([Number.NaN, Infinity, 3]);
assert.equal(a.max, 3, "non-finite values are ignored");
assert.ok(axisFor([0.001], 0.01).max >= 0.01, "a tiny floor still gives an axis");
for (const top of [0.4, 1.7, 3.3, 9.9, 42, 99.9, 1234]) {
  const ax = axisFor([top]);
  assert.ok(ax.max >= top, `the axis holds ${top}`);
  assert.ok(ax.ticks.length >= 2 && ax.ticks.length <= 6, `${top}: a readable number of labels`);
  assert.ok(ax.max < top * 2 + 1, `${top}: the axis does not waste more than the next nice step`);
}

// --- seriesOf ---------------------------------------------------------------------------------------------------------------
let s = seriesOf([], 60);
assert.equal(s.filled, 0);
assert.equal(s.lines.est.length, 60, "an empty history still has every slot");
assert.ok(s.lines.est.every((v) => v === null) && s.refused.every((v) => v === 0));

s = seriesOf([second(1), second(2, { est_ms: 3.1 })], 5);
assert.equal(s.filled, 2);
assert.deepEqual(s.lines.est, [null, null, null, 2.7, 3.1], "right aligned: the newest second is the last slot");
assert.deepEqual(s.lines.rtt, [null, null, null, 1.2, 1.2]);
assert.deepEqual(s.lines.pc, [null, null, null, 0.1, 0.1], "the PC line is the worst time of the second");
assert.deepEqual(s.lines.wait, [null, null, null, 1.4, 1.4], "the ESP32 wait is microseconds in STATS and milliseconds on the graph");
assert.deepEqual(s.refused, [0, 0, 0, 2, 2]);

s = seriesOf([second(1), second(2, { est_ms: null, rtt_ms: null, esp: null, pc_ms: null }), second(3)], 3);
assert.deepEqual(s.lines.est, [2.7, null, 2.7], "a second without a value breaks the line");
assert.deepEqual(s.lines.rtt, [1.2, null, 1.2]);
assert.deepEqual(s.lines.wait, [1.4, null, 1.4], "no STATS, no wait");
assert.deepEqual(s.refused, [2, 0, 2], "no STATS counts as no refused report");

const many = Array.from({ length: 120 }, (_, i) => second(i, { est_ms: i }));
s = seriesOf(many, 60);
assert.equal(s.filled, 60);
assert.equal(s.lines.est[0], 60, "a 60 s span shows the newest 60 of 120");
assert.equal(s.lines.est[59], 119);
s = seriesOf(many, 120);
assert.equal(s.lines.est[0], 0, "a 120 s span shows all of them");
s = seriesOf([second(1, { est_ms: Number.NaN })], 2);
assert.deepEqual(s.lines.est, [null, null], "NaN is missing");

assert.equal(axisOfSeries(seriesOf([second(1, { est_ms: 4.2 })], 3)).max, 6, "one axis for all lines");
assert.equal(axisOfSeries(seriesOf([], 3)).max, 1);

// --- plot geometry ----------------------------------------------------------------------------------------------------------
const plot = plotOf({ w: 400, h: 200, left: 40, right: 10, top: 10, bottom: 20 });
assert.deepEqual(plot, { x0: 40, y0: 10, w: 350, h: 170 });
assert.deepEqual(plotOf({ w: 10, h: 10, left: 20 }), { x0: 20, y0: 0, w: 0, h: 10 }, "margins larger than the box leave no negative size");

assert.equal(slotX(0, 5, plot), 40, "the first slot is at the left edge");
assert.equal(slotX(4, 5, plot), 390, "the last slot is at the right edge");
assert.equal(slotX(2, 5, plot), 215);
assert.equal(slotX(0, 1, plot), 390, "a single slot sits at the right, where the newest value is");

assert.equal(slotAt(40, 5, plot), 0);
assert.equal(slotAt(390, 5, plot), 4);
assert.equal(slotAt(215, 5, plot), 2);
assert.equal(slotAt(100, 5, plot), 1, "the nearest slot");
assert.equal(slotAt(39, 5, plot), null, "left of the plot");
assert.equal(slotAt(391, 5, plot), null, "right of the plot");
assert.equal(slotAt(100, 0, plot), null, "no slots");
assert.equal(slotAt(100, 1, plot), 0);
assert.equal(slotAt(50, 5, { x0: 0, y0: 0, w: 0, h: 0 }), null, "no width");

const axis = { max: 5, step: 1, ticks: [0, 1, 2, 3, 4, 5] };
assert.equal(valueY(0, axis, plot), 180, "zero is the bottom of the plot");
assert.equal(valueY(5, axis, plot), 10, "the maximum is the top");
assert.equal(valueY(2.5, axis, plot), 95);
assert.equal(valueY(50, axis, plot), 10, "a value above the axis is clamped to the top");
assert.equal(valueY(-1, axis, plot), 180, "a negative value to the bottom");

const pts = linePoints([0, null, 5], axis, plot);
assert.deepEqual(pts, [{ x: 40, y: 180 }, null, { x: 390, y: 10 }], "missing values break the line, the others keep their slots");
assert.deepEqual(linePoints([], axis, plot), []);

// --- refused bars -----------------------------------------------------------------------------------------------------------
let rb = refusedBars([0, 0, 0], plot, 30);
assert.deepEqual(rb.bars, [], "no refused reports, no bars");
assert.equal(rb.max, 1);
rb = refusedBars([0, 2, 4, 0], { x0: 0, y0: 0, w: 100, h: 100 }, 20);
assert.equal(rb.max, 4);
assert.equal(rb.bars.length, 2, "only the seconds with a refused report");
assert.deepEqual(rb.bars[1], { x: 50, y: 80, w: 24, h: 20 }, "the largest bar fills the band, at the bottom");
assert.equal(rb.bars[0].h, 10, "half the count, half the height");
assert.equal(refusedBars([1, 0], { x0: 0, y0: 0, w: 100, h: 100 }, 20).bars[0].h, 20, "a single refused report is as tall as the band (scale floor 1)");
assert.ok(refusedBars([0, 1000], { x0: 0, y0: 0, w: 100, h: 100 }, 20).bars.every((b) => b.h <= 20));
assert.deepEqual(refusedBars([], plot, 20).bars, [], "no seconds");

// --- the tile readouts ------------------------------------------------------------------------------------------------------
assert.equal(gapText(8, 8), "gap=8");
assert.equal(gapText(8, 32), "gap=8 (eff 32!)", "the back-off warning, as Python writes it");
assert.equal(gapText(8, null), "gap=8");
assert.equal(gapText(8, undefined), "gap=8");
assert.equal(sniffMs(0), 0, "0 slots is active mode");
assert.equal(sniffMs(18), 11.25, "slots of 0.625 ms");
assert.equal(oneWayMs(1.2), 0.6);
assert.equal(oneWayMs(null), null);
console.log("graph ok");
