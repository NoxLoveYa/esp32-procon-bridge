import { useEffect, useRef, useState, type MouseEvent } from "react";
import { useLatency, useStore } from "../store";
import { num } from "../ui/format";
import { axisOfSeries, linePoints, LINES, plotOf, refusedBars, seriesOf, slotAt, slotX, valueY, type Box, type LineId } from "../ui/graph";
import { DIM, LINE, useCanvas } from "./useCanvas";

const H = 240;
const MARGIN = { left: 44, right: 12, top: 22, bottom: 24 };
const BAND = 34; // px of the refused bars at the bottom of the plot
const FONT = "11px 'Segoe UI Variable Text', 'Segoe UI', sans-serif";
const REFUSED = "#ff5c6c";

const fmtAxis = (v: number) => (v >= 10 ? String(Math.round(v)) : String(Math.round(v * 100) / 100));

/** The width of an element, kept up to date: the graph is as wide as its card. Re-renders only when the width changes. */
function useWidth() {
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(640);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const measure = () => setWidth(Math.max(240, Math.floor(el.clientWidth)));
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return { ref, width };
}

/**
 * The latency of the last minute or two as lines (estimate, round trip, worst PC time, ESP32 wait: one millisecond axis) and
 * the refused reports as bars underneath. Drawn on a canvas from `useLatency`, in an animation frame, without React renders
 * (docs/APP-DESIGN.md section 10.2). The pointer reads one second off.
 */
export function TimeSeries() {
  const { ref: box, width } = useWidth();
  const hover = useRef<number | null>(null);
  const redraw = useRef<(() => void) | null>(null);
  const size: Box = { w: width, h: H, ...MARGIN };

  const draw = (ctx: CanvasRenderingContext2D, w: number, h: number) => {
    const span = useStore.getState().ui.graphSpan;
    const series = seriesOf(useLatency.getState().seconds, span);
    const axis = axisOfSeries(series);
    const plot = plotOf({ ...size, w, h });
    ctx.font = FONT;
    ctx.lineWidth = 1;

    // the grid and the millisecond labels
    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    for (const t of axis.ticks) {
      const y = Math.round(valueY(t, axis, plot)) + 0.5;
      ctx.strokeStyle = t === 0 ? "rgba(255,255,255,0.22)" : "rgba(255,255,255,0.06)";
      ctx.beginPath();
      ctx.moveTo(plot.x0, y);
      ctx.lineTo(plot.x0 + plot.w, y);
      ctx.stroke();
      ctx.fillStyle = DIM;
      ctx.fillText(fmtAxis(t), plot.x0 - 6, y);
    }
    ctx.fillText("ms", plot.x0 - 6, plot.y0 - 14);

    // the time labels: seconds ago, the newest at the right
    ctx.textBaseline = "top";
    ctx.fillStyle = DIM;
    for (const ago of span === 60 ? [60, 45, 30, 15, 0] : [120, 90, 60, 30, 0]) {
      const x = slotX(span - 1 - ago, span, plot);
      ctx.textAlign = ago === span ? "left" : ago === 0 ? "right" : "center";
      ctx.fillText(ago === 0 ? "now" : `-${ago} s`, ago === 0 ? plot.x0 + plot.w : Math.max(plot.x0, x), plot.y0 + plot.h + 6);
    }

    // refused reports: bars in their own band
    const { bars, max } = refusedBars(series.refused, plot, BAND);
    ctx.fillStyle = "rgba(255,92,108,0.55)";
    for (const b of bars) ctx.fillRect(b.x, b.y, b.w, b.h);
    if (bars.length > 0) {
      ctx.fillStyle = REFUSED;
      ctx.textAlign = "left";
      ctx.textBaseline = "bottom";
      ctx.fillText(`refused/s, up to ${max}`, plot.x0 + 4, plot.y0 + plot.h - BAND - 2);
    }

    // the lines: the estimate on top and heavier
    for (const l of [...LINES].reverse()) {
      ctx.strokeStyle = l.color;
      ctx.lineWidth = l.id === "est" ? 2 : 1.25;
      ctx.lineJoin = "round";
      ctx.beginPath();
      let pen = false;
      for (const p of linePoints(series.lines[l.id], axis, plot)) {
        if (!p) {
          pen = false;
          continue;
        }
        if (pen) ctx.lineTo(p.x, p.y);
        else ctx.moveTo(p.x, p.y);
        pen = true;
      }
      ctx.stroke();
    }

    if (series.filled === 0) {
      ctx.fillStyle = DIM;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText("Waiting for data. The graph fills once the bridge runs.", plot.x0 + plot.w / 2, plot.y0 + plot.h / 2 - 20);
      return;
    }

    // the pointer: a rule through one second and a box with its numbers
    const slot = hover.current;
    if (slot === null || slot >= span) return;
    const x = Math.round(slotX(slot, span, plot)) + 0.5;
    ctx.strokeStyle = LINE;
    ctx.beginPath();
    ctx.moveTo(x, plot.y0);
    ctx.lineTo(x, plot.y0 + plot.h);
    ctx.stroke();
    const ago = span - 1 - slot;
    const rows: [string, string, string][] = [["", ago === 0 ? "now" : `${ago} s ago`, ""]];
    for (const l of LINES) {
      const v = series.lines[l.id][slot];
      rows.push([l.color, l.label, v === null ? "n/a" : `${num(v, 2)} ms`]);
    }
    rows.push([REFUSED, "Refused", String(series.refused[slot])]);
    const boxW = 150;
    const boxH = 8 + rows.length * 16;
    const bx = x + 10 + boxW > plot.x0 + plot.w ? x - 10 - boxW : x + 10;
    ctx.fillStyle = "rgba(16,20,26,0.92)";
    ctx.strokeStyle = "rgba(255,255,255,0.14)";
    ctx.fillRect(bx, plot.y0 + 4, boxW, boxH);
    ctx.strokeRect(bx + 0.5, plot.y0 + 4.5, boxW - 1, boxH - 1);
    ctx.textBaseline = "middle";
    rows.forEach(([color, name, value], i) => {
      const y = plot.y0 + 4 + 12 + i * 16;
      if (color) {
        ctx.fillStyle = color;
        ctx.fillRect(bx + 8, y - 3, 6, 6);
      }
      ctx.fillStyle = color ? "#eceff3" : DIM;
      ctx.textAlign = "left";
      ctx.fillText(name, bx + (color ? 20 : 8), y);
      ctx.textAlign = "right";
      ctx.fillText(value, bx + boxW - 8, y);
    });
  };

  const canvas = useCanvas(width, H, draw, (cb) => {
    redraw.current = cb;
    const a = useLatency.subscribe(cb);
    const b = useStore.subscribe((s, p) => s.ui.graphSpan !== p.ui.graphSpan && cb());
    return () => {
      redraw.current = null;
      a();
      b();
    };
  });

  const move = (e: MouseEvent<HTMLCanvasElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    const span = useStore.getState().ui.graphSpan;
    const slot = slotAt(e.clientX - r.left, span, plotOf(size));
    if (slot !== hover.current) {
      hover.current = slot;
      redraw.current?.();
    }
  };
  const leave = () => {
    hover.current = null;
    redraw.current?.();
  };

  return (
    <div ref={box} className="timeseries">
      <canvas ref={canvas} style={{ width, height: H }} role="img" aria-label="Latency over time: estimate, round trip, worst PC time and ESP32 wait in milliseconds, refused reports per second" onMouseMove={move} onMouseLeave={leave} />
      <Legend />
    </div>
  );
}

/** What each line is, with its latest value. Re-renders once a second, when a second arrives. */
function Legend() {
  const last = useLatency((s) => s.seconds[s.seconds.length - 1] ?? null);
  const value = (id: LineId): string => {
    if (!last) return "n/a";
    const v = id === "est" ? last.est_ms : id === "rtt" ? (last.rtt_ms?.mean ?? null) : id === "pc" ? (last.pc_ms?.max ?? null) : last.esp ? last.esp.wait_avg_us / 1000 : null;
    return v === null ? "n/a" : `${num(v, 2)} ms`;
  };
  return (
    <ul className="legend">
      {LINES.map((l) => (
        <li key={l.id}>
          <span className="lg-line" style={{ background: l.color }} />
          {l.label} <span className="mono dim">{value(l.id)}</span>
        </li>
      ))}
      <li>
        <span className="lg-bar" style={{ background: REFUSED }} />
        Refused reports <span className="mono dim">{last?.esp ? `${last.esp.refused}/s` : "n/a"}</span>
      </li>
    </ul>
  );
}
