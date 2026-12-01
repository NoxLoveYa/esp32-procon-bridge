import { useLatency } from "../store";
import { sparkline } from "../ui/spark";
import { ACCENT, DIM, useCanvas } from "./useCanvas";

const SLOTS = 60;

/** The estimated latency of the last 60 seconds as a line, drawn on a canvas from `useLatency` without React renders. */
export function Sparkline({ width: W = 240, height: H = 44 }: { width?: number; height?: number }) {
  const draw = (ctx: CanvasRenderingContext2D, w: number, h: number) => {
    const values = useLatency.getState().seconds.slice(-SLOTS).map((s) => s.est_ms);
    const { points } = sparkline(values, SLOTS, w, h, 3);
    ctx.lineWidth = 1.5;
    ctx.strokeStyle = ACCENT;
    ctx.lineJoin = "round";
    ctx.beginPath();
    let pen = false;
    for (const p of points) {
      if (!p) {
        pen = false;
        continue;
      }
      if (pen) ctx.lineTo(p.x, p.y);
      else ctx.moveTo(p.x, p.y);
      pen = true;
    }
    ctx.stroke();
    if (points.length === 0) {
      ctx.fillStyle = DIM;
      ctx.font = "11px 'Segoe UI Variable Text', 'Segoe UI', sans-serif";
      ctx.fillText("waiting for data", 4, h / 2 + 4);
    }
  };
  const ref = useCanvas(W, H, draw, useLatency.subscribe);
  return <canvas ref={ref} className="spark" style={{ width: W, height: H }} role="img" aria-label="Estimated latency, last 60 seconds" />;
}
