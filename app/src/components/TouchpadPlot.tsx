import { type PointerEvent } from "react";
import type { MockBackend } from "../mock";
import { useLive, useStore } from "../store";
import { PAD_H, PAD_H_DS4, PAD_W } from "../ui/touchCurve";
import { ACCENT, DIM, LINE, TOUCH, useCanvas } from "./useCanvas";

/** The fake backend, when the page runs on it: the plot then takes a finger dragged on it (`mock.touchAt`). */
const mockOf = () => (window as unknown as { __mock?: MockBackend }).__mock;

/**
 * The touchpad of the pad as the live view shows it: a box with the pad's proportions (1920 x 1080, a DualShock 4 is 942 high), up to two
 * finger dots, and an arrow from the finger for what the touchpad adds to the stick (`width` CSS pixels wide). Drawn from `useLive`
 * without React renders. On the fake backend a finger can be dragged on it.
 */
export function TouchpadPlot({ width: WIDTH = 140 }: { width?: number }) {
  const ds4 = useStore((s) => s.bridge?.controller?.layout === "ds4");
  const height = Math.round((WIDTH * (ds4 ? PAD_H_DS4 : PAD_H)) / PAD_W);
  const padH = ds4 ? PAD_H_DS4 : PAD_H;
  /** The longest the velocity arrow gets (at full deflection), in CSS pixels. */
  const arrow = WIDTH * 0.18;

  const draw = (ctx: CanvasRenderingContext2D, w: number, h: number) => {
    ctx.lineWidth = 1;
    ctx.strokeStyle = LINE;
    ctx.beginPath();
    ctx.roundRect(0.5, 0.5, w - 1, h - 1, 8);
    ctx.stroke();
    const live = useLive.getState().live;
    if (!live) return;
    const at = (p: [boolean, number, number, number]): [number, number] => [(p[2] / PAD_W) * w, (p[3] / padH) * h];
    const [a, b] = live.ps.touch;
    if (b[0]) {
      const [x, y] = at(b);
      ctx.strokeStyle = DIM;
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.arc(x, y, 5, 0, Math.PI * 2);
      ctx.stroke();
    }
    if (!a[0]) return;
    const [x, y] = at(a);
    const out = live.touch?.out;
    const len = out ? Math.hypot(out[0], out[1]) : 0;
    if (out && len > 0.01) {
      // the stick's up is +y, the screen's is -y
      const ex = x + out[0] * arrow;
      const ey = y - out[1] * arrow;
      const ang = Math.atan2(ey - y, ex - x);
      ctx.strokeStyle = TOUCH;
      ctx.fillStyle = TOUCH;
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(x, y);
      ctx.lineTo(ex, ey);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(ex, ey);
      ctx.lineTo(ex - 6 * Math.cos(ang - 0.45), ey - 6 * Math.sin(ang - 0.45));
      ctx.lineTo(ex - 6 * Math.cos(ang + 0.45), ey - 6 * Math.sin(ang + 0.45));
      ctx.closePath();
      ctx.fill();
    }
    ctx.fillStyle = len > 0.01 ? TOUCH : ACCENT;
    ctx.shadowColor = len > 0.01 ? TOUCH : ACCENT;
    ctx.shadowBlur = 8;
    ctx.beginPath();
    ctx.arc(x, y, 4.5, 0, Math.PI * 2);
    ctx.fill();
    ctx.shadowBlur = 0;
  };

  const ref = useCanvas(WIDTH, height, draw, (cb) => useLive.subscribe(cb));

  // the fake backend only: a finger dragged on the box
  const touch = (down: boolean, e: PointerEvent<HTMLCanvasElement>) => {
    const mock = mockOf();
    if (!mock) return;
    const r = e.currentTarget.getBoundingClientRect();
    mock.touchAt(down, (e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height);
  };
  const draggable = typeof window !== "undefined" && mockOf() !== undefined;

  return (
    <canvas
      ref={ref}
      className="touch-plot"
      style={{ width: WIDTH, height, touchAction: "none", cursor: draggable ? "crosshair" : undefined }}
      role="img"
      aria-label="Touchpad"
      title={draggable ? "Fake backend: drag here to put a finger on the pad." : undefined}
      onPointerDown={(e) => {
        if (!draggable) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        touch(true, e);
      }}
      onPointerMove={(e) => draggable && e.currentTarget.hasPointerCapture(e.pointerId) && touch(true, e)}
      onPointerUp={(e) => draggable && touch(false, e)}
      onPointerCancel={(e) => draggable && touch(false, e)}
    />
  );
}
