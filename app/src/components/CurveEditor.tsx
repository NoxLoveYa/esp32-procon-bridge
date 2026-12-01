import { useRef, type KeyboardEvent, type PointerEvent } from "react";
import type { TouchCfg } from "../api";
import { useLive, useStore } from "../store";
import { MAX_POINTS, addPoint, addPointAfter, inputOf, mToSpeed, movePoint, removePoint, responseAt, withPoint, type Point } from "../ui/touchCurve";
import { curveProblem } from "../ui/touchForm";
import { NumberField } from "./NumberField";
import { ACCENT, DIM, LINE, useCanvas } from "./useCanvas";

/** The plot's margin inside the canvas: speed runs left to right and deflection bottom to top, both 0 to 1. */
const PAD = 12;
const WARN = "rgba(255,184,77,0.7)";
const CURVE_PATH = "mapping.touchpad.curve";

/**
 * The response curve: finger speed (left to right, 1 = full-scale speed at this sensitivity) against the stick deflection the touchpad
 * adds (bottom to top). It draws what the settings do together: the deadzone band on the speed axis, the curve stretched over the
 * rest, the max-deflection ceiling, and, from the live frames, the operating point (no React renders, as the sticks are drawn).
 *
 * A custom curve has handles. Each is a button over the canvas, so Tab visits the points: drag moves one, the arrows nudge it by
 * 0.01 (Shift: 0.1), Enter adds a point after it, Delete or a right click removes it. Double-click on the plot adds a point. The end
 * points move in y only. The table under the plot is the same editor in numbers.
 */
export function CurveEditor({ size: SIZE = 240 }: { size?: number }) {
  const SIDE = SIZE - 2 * PAD;
  const sx = (n: number) => PAD + n * SIDE;
  const sy = (v: number) => PAD + SIDE - v * SIDE;
  const cfg = useStore((s) => s.settings?.mapping.touchpad ?? null);
  const editSetting = useStore((s) => s.editSetting);
  const box = useRef<HTMLDivElement>(null);
  const drag = useRef<number | null>(null);

  const draw = (ctx: CanvasRenderingContext2D) => {
    const t = useStore.getState().settings?.mapping.touchpad;
    if (!t) return;
    ctx.lineWidth = 1;
    ctx.strokeStyle = LINE;
    ctx.beginPath();
    for (let k = 0; k <= 4; k++) {
      ctx.moveTo(sx(k / 4), sy(0));
      ctx.lineTo(sx(k / 4), sy(1));
      ctx.moveTo(sx(0), sy(k / 4));
      ctx.lineTo(sx(1), sy(k / 4));
    }
    ctx.stroke();

    // the deadzone: speeds up to here do nothing, and the curve starts after it
    if (t.deadzone > 0) {
      ctx.fillStyle = "rgba(255,184,77,0.09)";
      ctx.fillRect(sx(0), sy(1), t.deadzone * SIDE, SIDE);
      ctx.save();
      ctx.setLineDash([3, 3]);
      ctx.strokeStyle = WARN;
      ctx.beginPath();
      ctx.moveTo(sx(t.deadzone), sy(0));
      ctx.lineTo(sx(t.deadzone), sy(1));
      ctx.stroke();
      ctx.restore();
    }
    // the ceiling
    if (t.max_deflection < 1) {
      ctx.save();
      ctx.setLineDash([3, 3]);
      ctx.strokeStyle = WARN;
      ctx.beginPath();
      ctx.moveTo(sx(0), sy(t.max_deflection));
      ctx.lineTo(sx(1), sy(t.max_deflection));
      ctx.stroke();
      ctx.restore();
    }

    // the response: deadzone, then the curve, then the ceiling
    ctx.strokeStyle = ACCENT;
    ctx.lineWidth = 2;
    ctx.lineJoin = "round";
    ctx.beginPath();
    for (let i = 0; i <= 200; i++) {
      const n = i / 200;
      if (i === 0) ctx.moveTo(sx(n), sy(responseAt(t, n)));
      else ctx.lineTo(sx(n), sy(responseAt(t, n)));
    }
    ctx.stroke();

    // where the finger is now
    const live = useLive.getState().live?.touch;
    if (live && live.speed > 0) {
      const n = Math.min(1, inputOf(live.speed, t.sensitivity));
      const v = live.c * t.max_deflection;
      ctx.save();
      ctx.setLineDash([2, 3]);
      ctx.strokeStyle = DIM;
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(sx(n), sy(0));
      ctx.lineTo(sx(n), sy(v));
      ctx.lineTo(sx(0), sy(v));
      ctx.stroke();
      ctx.restore();
      ctx.fillStyle = ACCENT;
      ctx.shadowColor = ACCENT;
      ctx.shadowBlur = 8;
      ctx.beginPath();
      ctx.arc(sx(n), sy(v), 4, 0, Math.PI * 2);
      ctx.fill();
      ctx.shadowBlur = 0;
    }
  };

  const ref = useCanvas(SIZE, SIZE, draw, (cb) => {
    const a = useLive.subscribe(cb);
    const b = useStore.subscribe((s, p) => s.settings?.mapping.touchpad !== p.settings?.mapping.touchpad && cb());
    return () => (a(), b());
  });

  if (!cfg) return null;
  const custom = cfg.curve.kind === "custom" ? cfg.curve.points : null;
  const write = (points: Point[]) => editSetting(CURVE_PATH, { kind: "custom", points });

  /** A pointer position as (m, y) in the curve's own units: the curve's input after the deadzone, and its output before the ceiling. */
  const fromPointer = (e: { clientX: number; clientY: number }): [number, number] => {
    const r = box.current?.getBoundingClientRect();
    if (!r || r.width === 0) return [0, 0];
    const px = ((e.clientX - r.left) / r.width) * SIZE;
    const py = ((e.clientY - r.top) / r.height) * SIZE;
    const n = (px - PAD) / SIDE;
    const v = (PAD + SIDE - py) / SIDE;
    return [(n - cfg.deadzone) / (1 - cfg.deadzone), v / cfg.max_deflection];
  };

  const onDown = (i: number) => (e: PointerEvent<HTMLButtonElement>) => {
    if (e.button !== 0) return;
    drag.current = i;
    e.currentTarget.setPointerCapture(e.pointerId);
    e.currentTarget.focus();
    e.preventDefault();
  };
  const onMove = (e: PointerEvent<HTMLButtonElement>) => {
    if (drag.current === null || !custom) return;
    const [m, y] = fromPointer(e);
    write(movePoint(custom, drag.current, m, y));
  };
  const onUp = (e: PointerEvent<HTMLButtonElement>) => {
    drag.current = null;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
  };

  const onKey = (i: number) => (e: KeyboardEvent<HTMLButtonElement>) => {
    if (!custom) return;
    const step = e.shiftKey ? 0.1 : 0.01;
    const [x, y] = custom[i];
    const to = (nx: number, ny: number) => {
      e.preventDefault();
      write(movePoint(custom, i, nx, ny));
    };
    if (e.key === "ArrowLeft") to(x - step, y);
    else if (e.key === "ArrowRight") to(x + step, y);
    else if (e.key === "ArrowUp") to(x, y + step);
    else if (e.key === "ArrowDown") to(x, y - step);
    else if (e.key === "Enter") {
      e.preventDefault();
      write(addPointAfter(custom, i));
    } else if (e.key === "Delete" || e.key === "Backspace") {
      e.preventDefault();
      write(removePoint(custom, i));
    }
  };

  const addAtWidestGap = () => {
    if (!custom) return;
    let at = 0;
    for (let i = 1; i + 1 < custom.length; i++) if (custom[i + 1][0] - custom[i][0] > custom[at + 1][0] - custom[at][0]) at = i;
    write(addPointAfter(custom, at));
  };

  return (
    <div className="curve-editor">
      <div
        className="curve-plot"
        ref={box}
        style={{ width: SIZE, height: SIZE }}
        onDoubleClick={(e) => {
          if (!custom) return;
          const [m, y] = fromPointer(e);
          write(addPoint(custom, m, y));
        }}
      >
        <canvas ref={ref} style={{ width: SIZE, height: SIZE }} role="img" aria-label={`Response curve: ${describe(cfg)}`} />
        {custom?.map((p, i) => {
          const last = i === custom.length - 1;
          return (
            <button
              type="button"
              key={i}
              className="curve-handle"
              style={{ left: `${(sx(mToSpeed(p[0], cfg.deadzone)) / SIZE) * 100}%`, top: `${(sy(p[1] * cfg.max_deflection) / SIZE) * 100}%` }}
              aria-label={`Point ${i + 1} of ${custom.length}: input ${p[0].toFixed(2)}, output ${p[1].toFixed(2)}${i === 0 || last ? " (end point: moves up and down only)" : ""}`}
              title={`${p[0].toFixed(2)}, ${p[1].toFixed(2)}`}
              onPointerDown={onDown(i)}
              onPointerMove={onMove}
              onPointerUp={onUp}
              onPointerCancel={onUp}
              onDoubleClick={(e) => e.stopPropagation()}
              onContextMenu={(e) => {
                e.preventDefault();
                write(removePoint(custom, i));
              }}
              onKeyDown={onKey(i)}
            />
          );
        })}
      </div>
      <div className="curve-axes dim small" style={{ width: SIZE }}>
        <span>finger speed →</span>
        <span>↑ stick</span>
      </div>
      {custom && (
        <>
          <p className="small faint curve-help">Drag a point. Double-click adds one, right-click or Delete removes it. The arrow keys nudge a point by 0.01 (Shift: 0.1).</p>
          <table className="map curve-points" aria-label="Points of the custom curve">
            <thead>
              <tr>
                <th>#</th>
                <th>Input</th>
                <th>Output</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {custom.map((p, i) => {
                const end = i === 0 || i === custom.length - 1;
                const check = (nx: number, ny: number) => {
                  const why = curveProblem({ kind: "custom", points: withPoint(custom, i, nx, ny) });
                  return why ? `touchpad.curve: ${why}` : null;
                };
                return (
                  <tr key={i}>
                    <td className="mono dim">{i + 1}</td>
                    <td>
                      <NumberField short label={`Point ${i + 1} input`} value={p[0]} disabled={end} validate={(v) => check(v, p[1])} onChange={(v) => write(withPoint(custom, i, v, p[1]))} />
                    </td>
                    <td>
                      <NumberField short label={`Point ${i + 1} output`} value={p[1]} validate={(v) => check(p[0], v)} onChange={(v) => write(withPoint(custom, i, p[0], v))} />
                    </td>
                    <td>
                      <button type="button" className="ghost link" disabled={end || custom.length <= 2} onClick={() => write(removePoint(custom, i))} aria-label={`Remove point ${i + 1}`}>
                        Remove
                      </button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          <div className="row-actions">
            <button type="button" disabled={custom.length >= MAX_POINTS} onClick={addAtWidestGap}>
              Add a point
            </button>
            <span className="small dim">{custom.length} of {MAX_POINTS} points</span>
          </div>
        </>
      )}
    </div>
  );
}

/** The curve in words, for the plot's label. */
function describe(t: TouchCfg): string {
  const c = t.curve;
  switch (c.kind) {
    case "linear": return "linear";
    case "power": return `power ${c.exponent}`;
    case "s_curve": return `S-curve, steepness ${c.steepness}`;
    case "custom": return `custom, ${c.points.length} points`;
  }
}
