export interface SparkPoint {
  x: number;
  y: number;
}

export interface Spark {
  /** One entry per value; null where the value was missing (the line breaks there). */
  points: (SparkPoint | null)[];
  min: number;
  max: number;
}

/**
 * Scales a series into a `w` x `h` box with `pad` px all round: x spreads the slots (the newest value at the right edge, an
 * absent older one leaves the left empty when `slots` is larger than the series), y runs up with the value, between the
 * lowest and the highest, a flat series in the middle. The mini latency graph of the Overview draws it.
 */
export function sparkline(values: readonly (number | null)[], slots: number, w: number, h: number, pad = 2): Spark {
  const real = values.filter((v): v is number => v !== null && Number.isFinite(v));
  const min = real.length ? Math.min(...real) : 0;
  const max = real.length ? Math.max(...real) : 0;
  const span = max - min;
  const offset = Math.max(0, slots - values.length);
  const stepX = slots > 1 ? (w - 2 * pad) / (slots - 1) : 0;
  const points = values.map((v, i) => {
    if (v === null || !Number.isFinite(v)) return null;
    const t = span === 0 ? 0.5 : (v - min) / span;
    return { x: pad + (offset + i) * stepX, y: h - pad - t * (h - 2 * pad) };
  });
  return { points, min, max };
}
