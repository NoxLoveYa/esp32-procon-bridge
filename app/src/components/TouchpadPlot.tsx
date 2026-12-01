import { useEffect, useRef, type PointerEvent } from "react";
import type { MockBackend } from "../mock";
import { useLive, useStore } from "../store";
import { PAD_H, PAD_H_DS4, PAD_W } from "../ui/touchCurve";
import { ACCENT, DIM, LINE, TOUCH, useCanvas } from "./useCanvas";

const WIDTH = 308;
/** The longest the velocity arrow gets (at full deflection), in CSS pixels. */
const ARROW = 56;

/** The fake backend, when the page runs on it: the plot then takes a finger dragged on it (`mock.touchAt`). */
const mockOf = () => (window as unknown as { __mock?: MockBackend }).__mock;

/**
 * The touchpad of the pad as the live view of the touchpad joystick shows it: a box with the pad's proportions (1920 x 1080, a
 * DualShock 4 is 942 high), up to two finger dots, and an arrow from the finger for what the touchpad adds to the stick. Drawn
 * from `useLive` without React renders. On the fake backend a finger can be dragged on it.
 */
export function TouchpadPlot() {
  const text = useRef<HTMLDivElement>(null);
  const ds4 = useStore((s) => s.bridge?.controller?.layout === "ds4");
  const height = Math.round((WIDTH * (ds4 ? PAD_H_DS4 : PAD_H)) / PAD_W);
  const padH = ds4 ? PAD_H_DS4 : PAD_H;

  const draw = (ctx: CanvasRenderingContext2D, w: number, h: number) => {
    ctx.lineWidth = 1;
    ctx.strokeStyle = LINE;
    ctx.beginPath();
    ctx.roundRect(0.5, 0.5, w - 1, h - 1, 10);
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
      ctx.arc(x, y, 6, 0, Math.PI * 2);
      ctx.stroke();
    }
    if (!a[0]) return;
    const [x, y] = at(a);
    const out = live.touch?.out;
    const len = out ? Math.hypot(out[0], out[1]) : 0;
    if (out && len > 0.01) {
      // the stick's up is +y, the screen's is -y
      const ex = x + out[0] * ARROW;
      const ey = y - out[1] * ARROW;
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
      ctx.lineTo(ex - 7 * Math.cos(ang - 0.45), ey - 7 * Math.sin(ang - 0.45));
      ctx.lineTo(ex - 7 * Math.cos(ang + 0.45), ey - 7 * Math.sin(ang + 0.45));
      ctx.closePath();
      ctx.fill();
    }
    ctx.fillStyle = ACCENT;
    ctx.shadowColor = ACCENT;
    ctx.shadowBlur = 8;
    ctx.beginPath();
    ctx.arc(x, y, 5, 0, Math.PI * 2);
    ctx.fill();
    ctx.shadowBlur = 0;
  };

  const ref = useCanvas(WIDTH, height, draw, (cb) => useLive.subscribe(cb));

  useEffect(() => {
    const write = () => {
      const live = useLive.getState().live;
      if (!text.current) return;
      if (!live) {
        text.current.textContent = "no controller";
        return;
      }
      const t = live.touch;
      const finger = live.ps.touch[0][0] ? `finger ${live.ps.touch[0][2]},${live.ps.touch[0][3]}` : "no finger";
      text.current.textContent = t ? `${finger} · ${t.speed.toFixed(2)} w/s → ${fmt(t.out[0])}, ${fmt(t.out[1])}` : finger;
    };
    write();
    return useLive.subscribe(write);
  }, []);

  // the fake backend only: a finger dragged on the box
  const touch = (down: boolean, e: PointerEvent<HTMLCanvasElement>) => {
    const mock = mockOf();
    if (!mock) return;
    const r = e.currentTarget.getBoundingClientRect();
    mock.touchAt(down, (e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height);
  };
  const draggable = typeof window !== "undefined" && mockOf() !== undefined;

  return (
    <figure className="stick touchpad">
      <canvas
        ref={ref}
        style={{ width: WIDTH, height, touchAction: "none", cursor: draggable ? "crosshair" : undefined }}
        role="img"
        aria-label="Touchpad"
        onPointerDown={(e) => {
          if (!draggable) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          touch(true, e);
        }}
        onPointerMove={(e) => draggable && e.currentTarget.hasPointerCapture(e.pointerId) && touch(true, e)}
        onPointerUp={(e) => draggable && touch(false, e)}
        onPointerCancel={(e) => draggable && touch(false, e)}
      />
      <figcaption style={{ maxWidth: WIDTH }}>
        <b>Touchpad</b>
        <div className="mono dim" ref={text} />
        {draggable && <small className="faint">Fake backend: drag here to put a finger on the pad.</small>}
      </figcaption>
    </figure>
  );
}

const fmt = (v: number): string => `${v >= 0 ? "+" : "−"}${Math.abs(v).toFixed(2)}`;
