import type { LatencySecond } from "../api";

/**
 * The scaling behind the Latency section: which numbers the time series draws, how its axis is chosen, where each value lands
 * on the canvas, and the two readouts the tiles need (gap with back-off, sniff interval). Pure, so `graph.test.ts` can check it.
 */

/** The lines of the time series, in the order they are drawn and listed. All in milliseconds. */
export const LINES = [
  { id: "est", label: "Estimate", color: "#2ee6d6" },
  { id: "rtt", label: "Round trip", color: "#7aa2ff" },
  { id: "pc", label: "PC max", color: "#c58bff" },
  { id: "wait", label: "ESP32 wait", color: "#ffb84d" },
] as const;

export type LineId = (typeof LINES)[number]["id"];

export interface Series {
  /** One array per line, `span` slots each, the newest second last; null where the second had no value (the line breaks). */
  lines: Record<LineId, (number | null)[]>;
  /** Refused reports per second, bars; 0 where there was no STATS. */
  refused: number[];
  /** How many of the slots hold a real second (the rest, at the left, is empty). */
  filled: number;
}

const finite = (v: number | null | undefined): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);

/**
 * The last `span` seconds as the series of the graph, right aligned: with fewer seconds than `span` the left stays empty,
 * as the mini graph of the Overview does. `est` is the estimate, `rtt` the mean round trip, `pc` the worst PC time of the
 * second, `wait` the mean ESP32 wait before the send call (STATS reports microseconds).
 */
export function seriesOf(seconds: readonly LatencySecond[], span: number): Series {
  const recent = span > 0 ? seconds.slice(-span) : [];
  const pad = (a: (number | null)[]) => [...new Array<null>(span - recent.length).fill(null), ...a];
  return {
    lines: {
      est: pad(recent.map((s) => finite(s.est_ms))),
      rtt: pad(recent.map((s) => finite(s.rtt_ms?.mean))),
      pc: pad(recent.map((s) => finite(s.pc_ms?.max))),
      wait: pad(recent.map((s) => (s.esp ? finite(s.esp.wait_avg_us / 1000) : null))),
    },
    refused: [...new Array<number>(span - recent.length).fill(0), ...recent.map((s) => s.esp?.refused ?? 0)],
    filled: recent.length,
  };
}

export interface Axis {
  /** The top of the axis; the bottom is always 0. */
  max: number;
  step: number;
  /** 0, step, 2 step, … max. */
  ticks: number[];
}

/** The smallest "nice" number (1, 2, 2.5, 5 or 10 times a power of ten) that is at least `v`. */
export function niceCeil(v: number): number {
  if (!Number.isFinite(v) || v <= 0) return 1;
  const mag = 10 ** Math.floor(Math.log10(v));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * mag >= v - mag * 1e-9) return round(m * mag);
  return round(10 * mag);
}

const round = (v: number) => Math.round(v * 1e9) / 1e9;

/**
 * The y axis from 0 to a nice maximum above the highest value, with at most `maxTicks` + 1 labels. `floor` keeps a quiet link
 * from stretching a 0.03 ms wobble over the whole height: the axis never shows less than that many milliseconds.
 */
export function axisFor(values: readonly (number | null)[], floor = 1, maxTicks = 4): Axis {
  const real = values.filter((v): v is number => v !== null && Number.isFinite(v));
  const top = Math.max(floor, ...real, 0);
  const step = niceCeil(top / maxTicks);
  const max = round(Math.ceil(round(top / step)) * step);
  const ticks: number[] = [];
  for (let t = 0; t <= max + step * 1e-9; t += step) ticks.push(round(t));
  return { max, step, ticks };
}

/** The axis for every line together (one scale, so the lines can be compared). */
export function axisOfSeries(series: Series, floor = 1): Axis {
  return axisFor(LINES.flatMap((l) => series.lines[l.id]), floor);
}

export interface Box {
  w: number;
  h: number;
  /** Space kept free left, right, top and bottom for labels. */
  left?: number;
  right?: number;
  top?: number;
  bottom?: number;
}

export interface Plot {
  x0: number;
  y0: number;
  w: number;
  h: number;
}

/** The drawing area inside the margins. */
export function plotOf(box: Box): Plot {
  const left = box.left ?? 0;
  const top = box.top ?? 0;
  return { x0: left, y0: top, w: Math.max(0, box.w - left - (box.right ?? 0)), h: Math.max(0, box.h - top - (box.bottom ?? 0)) };
}

export interface Point {
  x: number;
  y: number;
}

/** The x of slot `i` of `slots`: slot 0 at the left edge of the plot, the last one at the right edge. */
export function slotX(i: number, slots: number, plot: Plot): number {
  return slots > 1 ? plot.x0 + (i * plot.w) / (slots - 1) : plot.x0 + plot.w;
}

/** The slot under a pointer at `x` (a canvas coordinate), or null outside the plot. */
export function slotAt(x: number, slots: number, plot: Plot): number | null {
  if (slots < 1 || plot.w <= 0 || x < plot.x0 || x > plot.x0 + plot.w) return null;
  if (slots === 1) return 0;
  return Math.min(slots - 1, Math.max(0, Math.round(((x - plot.x0) / plot.w) * (slots - 1))));
}

/** A value on the axis to a y on the canvas (0 at the bottom of the plot, `axis.max` at the top; a larger value is clamped to the top). */
export function valueY(v: number, axis: Axis, plot: Plot): number {
  const t = axis.max > 0 ? Math.min(1, Math.max(0, v / axis.max)) : 0;
  return plot.y0 + plot.h - t * plot.h;
}

/** The points of one line on a fixed axis; null where the value is missing, so the drawing lifts the pen there. */
export function linePoints(values: readonly (number | null)[], axis: Axis, plot: Plot): (Point | null)[] {
  return values.map((v, i) => (v === null || !Number.isFinite(v) ? null : { x: slotX(i, values.length, plot), y: valueY(v, axis, plot) }));
}

export interface Bar {
  x: number;
  y: number;
  w: number;
  h: number;
}

/**
 * The refused bars: they sit on their own scale in a band at the bottom of the plot (`band` px tall), so one refused report
 * is visible next to a 5 ms peak. A bar for 0 is not drawn. Returns the bars and the scale's maximum.
 */
export function refusedBars(values: readonly number[], plot: Plot, band: number): { bars: Bar[]; max: number } {
  const max = Math.max(1, ...values.filter((v) => Number.isFinite(v)));
  const slot = values.length > 0 ? plot.w / values.length : 0;
  const width = Math.max(1, slot - 1);
  const bars: Bar[] = [];
  values.forEach((v, i) => {
    if (!(v > 0)) return;
    const h = Math.max(2, (Math.min(v, max) / max) * band);
    bars.push({ x: plot.x0 + i * slot, y: plot.y0 + plot.h - h, w: width, h });
  });
  return { bars, max };
}

/** `gap=8`, or `gap=8 (eff 32!)` when the firmware's congestion back-off raised it: Python `format_gap`. */
export function gapText(gap: number, eff: number | null | undefined): string {
  return eff !== null && eff !== undefined && eff !== gap ? `gap=${gap} (eff ${eff}!)` : `gap=${gap}`;
}

/** The sniff interval STATS reports in 0.625 ms slots; 0 slots is active mode (no sniff). */
export function sniffMs(slots: number): number {
  return slots * 0.625;
}

/** The serial one-way time: half the round trip, which is how `est` counts it. */
export function oneWayMs(rttMs: number | null | undefined): number | null {
  return rttMs === null || rttMs === undefined ? null : rttMs / 2;
}
