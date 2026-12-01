import { useEffect, useRef } from "react";
import { useLive, useStore } from "../store";
import { psStick, switchStick } from "../ui/pad";
import { ACCENT, DIM, LINE, TOUCH, useCanvas } from "./useCanvas";

const SIZE = 148;

/**
 * One stick on a canvas: the unit circle, the deadzone circle, the pad's own position (hollow) and the position the Switch
 * gets (filled, 12-bit, centre 2048). They differ by the corner clamp, the deadzone and the scaling. Drawn from `useLive`
 * without React renders; the numbers under the plot are written to the DOM the same way. In touchpad joystick mode the target stick
 * also shows a thin arrow for what the touchpad adds.
 */
export function StickPlot({ which }: { which: "left" | "right" }) {
  const text = useRef<HTMLDivElement>(null);
  const label = which === "left" ? "Left stick" : "Right stick";

  const read = () => {
    const live = useLive.getState().live;
    if (!live) return null;
    const [px, py] = which === "left" ? [live.ps.lx, live.ps.ly] : [live.ps.rx, live.ps.ry];
    const [sx, sy] = which === "left" ? live.sw.ls : live.sw.rs;
    return { px, py, sx, sy };
  };

  const draw = (ctx: CanvasRenderingContext2D, w: number, h: number) => {
    const cx = w / 2;
    const cy = h / 2;
    const r = w / 2 - 10;
    ctx.lineWidth = 1;
    ctx.strokeStyle = LINE;
    ctx.beginPath();
    ctx.arc(cx, cy, r, 0, Math.PI * 2);
    ctx.moveTo(cx - r, cy);
    ctx.lineTo(cx + r, cy);
    ctx.moveTo(cx, cy - r);
    ctx.lineTo(cx, cy + r);
    ctx.stroke();

    const deadzone = useStore.getState().settings?.mapping.deadzone ?? 0;
    if (deadzone > 0) {
      ctx.save();
      ctx.setLineDash([3, 3]);
      ctx.strokeStyle = "rgba(255,184,77,0.7)";
      ctx.beginPath();
      ctx.arc(cx, cy, r * deadzone, 0, Math.PI * 2);
      ctx.stroke();
      ctx.restore();
    }

    const v = read();
    if (!v) return;
    // the touchpad's share, when it drives this stick: a thin arrow from the centre
    const tp = useStore.getState().settings?.mapping.touchpad;
    const out = tp?.mode === "joystick" && tp.stick === which ? useLive.getState().live?.touch?.out : undefined;
    if (out && Math.hypot(out[0], out[1]) > 0.01) {
      const ex = cx + out[0] * r;
      const ey = cy - out[1] * r;
      const ang = Math.atan2(ey - cy, ex - cx);
      ctx.strokeStyle = TOUCH;
      ctx.fillStyle = TOUCH;
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.moveTo(cx, cy);
      ctx.lineTo(ex, ey);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(ex, ey);
      ctx.lineTo(ex - 6 * Math.cos(ang - 0.45), ey - 6 * Math.sin(ang - 0.45));
      ctx.lineTo(ex - 6 * Math.cos(ang + 0.45), ey - 6 * Math.sin(ang + 0.45));
      ctx.closePath();
      ctx.fill();
    }
    const ps = psStick(v.px, v.py);
    const sw = switchStick(v.sx, v.sy);
    ctx.strokeStyle = DIM;
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    ctx.arc(cx + ps.x * r, cy - ps.y * r, 5.5, 0, Math.PI * 2);
    ctx.stroke();
    ctx.fillStyle = ACCENT;
    ctx.shadowColor = ACCENT;
    ctx.shadowBlur = 8;
    ctx.beginPath();
    ctx.arc(cx + sw.x * r, cy - sw.y * r, 3.5, 0, Math.PI * 2);
    ctx.fill();
    ctx.shadowBlur = 0;
  };

  const ref = useCanvas(SIZE, SIZE, draw, (cb) => {
    const a = useLive.subscribe(cb);
    const b = useStore.subscribe(
      (s, p) => (s.settings?.mapping.deadzone !== p.settings?.mapping.deadzone || s.settings?.mapping.touchpad !== p.settings?.mapping.touchpad) && cb(),
    );
    return () => (a(), b());
  });

  // the numbers: written straight to the DOM on every frame, no React render at 30 Hz
  useEffect(() => {
    const write = () => {
      const v = read();
      if (text.current) text.current.textContent = v ? `pad ${v.px},${v.py} → Switch ${v.sx},${v.sy}` : "no controller";
    };
    write();
    return useLive.subscribe(write);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [which]);

  return (
    <figure className="stick">
      <canvas ref={ref} style={{ width: SIZE, height: SIZE }} role="img" aria-label={label} />
      <figcaption>
        <b>{label}</b>
        <div className="mono dim" ref={text} />
      </figcaption>
    </figure>
  );
}
