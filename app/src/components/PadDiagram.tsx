import { memo, useEffect, useRef } from "react";
import { useLive, useStore } from "../store";
import { switchLabel, type Direction, type Layout, type PadButton } from "../ui/pad";
import {
  DPAD_ARM,
  FACE_R,
  STICK_CAP,
  STICK_WELL,
  VIEW,
  artShape,
  blankState,
  capOffset,
  geoOf,
  isDs4,
  mirrorBumper,
  padFamily,
  padFrameState,
  paddlesPerGrip,
  thresholdLevel,
  touchArrow,
  touchSpot,
  type ArtShape,
  type Bumper,
  type Geo,
  type PadFamily,
  type PadFrameState,
} from "../ui/padArt";
import { ARCS, AXES, LABELS, arcArrow, arcTrack, arrowDir, arrowLevel, leanOf, smooth, type Axis } from "../ui/motion";
import "./PadDiagram.css";

/** The longest the touchpad arrow gets (full deflection), in drawing units. */
const ARROW_MAX = 24;
/** How fast the turning arrows follow the rate and the drawing follows the attitude, ms: a pad at rest jitters, a swing is fast. */
const RATE_TAU = 70;
const LEAN_TAU = 160;
const VB = `0 0 ${VIEW.w} ${VIEW.h}`;

type Pt = readonly [number, number];

/** A rounded plus for the d-pad, its corners rounded by the stroke's round join (the path is inset by `r`). */
const plus = ([x, y]: Pt, arm: number, r: number): string => {
  const a = arm / 2 - r;
  const b = arm / 2 + arm - r;
  return `M${x - a} ${y - b}H${x + a}V${y - a}H${x + b}V${y + a}H${x + a}V${y + b}H${x - a}V${y + a}H${x - b}V${y - a}H${x - a}Z`;
};

const bumperRect = (b: Bumper) => ({ x: b.cx - b.w / 2, y: b.cy - b.h / 2, width: b.w, height: b.h, rx: b.h / 2 });
const turn = (b: Bumper): string => `rotate(${b.rot} ${b.cx} ${b.cy})`;

// --- the still layer: the body and the bases of the controls; drawn once, it only changes with the controller -----------------

const Under = memo(function Under({ family, geo, shape }: { family: PadFamily; geo: Geo; shape: ArtShape }) {
  const per = paddlesPerGrip(family);
  const id = (n: string) => `pa-${shape}-${n}`;
  const [fx, fy] = geo.face;
  const t = geo.touch;
  const face: Pt[] = [
    [fx, fy - 22],
    [fx, fy + 22],
    [fx - 22, fy],
    [fx + 22, fy],
  ];
  return (
    <svg className="pa-under" viewBox={VB} aria-hidden="true" focusable="false">
      <defs>
        <linearGradient id={id("body")} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#323a47" />
          <stop offset="0.45" stopColor="#222831" />
          <stop offset="1" stopColor="#14181f" />
        </linearGradient>
        <radialGradient id={id("sheen")} gradientUnits="userSpaceOnUse" cx="200" cy="96" r="200" fx="170" fy="70">
          <stop offset="0" stopColor="#fff" stopOpacity="0.07" />
          <stop offset="1" stopColor="#fff" stopOpacity="0" />
        </radialGradient>
        <linearGradient id={id("rim")} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#fff" stopOpacity="0.34" />
          <stop offset="0.5" stopColor="#fff" stopOpacity="0.1" />
          <stop offset="1" stopColor="#fff" stopOpacity="0.04" />
        </linearGradient>
        <linearGradient id={id("btn")} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#2c3440" />
          <stop offset="1" stopColor="#191e26" />
        </linearGradient>
        <linearGradient id={id("shoulder")} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#2a313c" />
          <stop offset="1" stopColor="#1a1f27" />
        </linearGradient>
        <radialGradient id={id("well")} cx="0.5" cy="0.45" r="0.6">
          <stop offset="0" stopColor="#07090c" />
          <stop offset="0.7" stopColor="#0d1015" />
          <stop offset="1" stopColor="#181d25" />
        </radialGradient>
        <linearGradient id={id("pad")} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#0b0e13" />
          <stop offset="1" stopColor="#12161d" />
        </linearGradient>
        <linearGradient id={id("paddle")} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#262d37" />
          <stop offset="1" stopColor="#10141a" />
        </linearGradient>
        <clipPath id={id("clip")}>
          <path d={geo.body} />
        </clipPath>
        <filter id={id("blur")} x="-20%" y="-20%" width="140%" height="140%">
          <feGaussianBlur stdDeviation="5" />
        </filter>
      </defs>

      {per > 0 && (
        <g className="pa-paddles">
          {geo.paddles.slice(0, per).flatMap((p, i) =>
            [p, mirrorBumper(p)].map((b, side) => <rect key={`${i}-${side}`} {...bumperRect(b)} transform={turn(b)} />),
          )}
        </g>
      )}

      <path className="pa-shadow" d={geo.body} />
      <path d={geo.body} fill={`url(#${id("body")})`} />
      <path d={geo.body} fill={`url(#${id("sheen")})`} />
      <g clipPath={`url(#${id("clip")})`}>
        <path d={geo.body} fill="none" stroke="#000" strokeOpacity="0.55" strokeWidth="18" filter={`url(#${id("blur")})`} />
      </g>
      <path d={geo.body} fill="none" stroke={`url(#${id("rim")})`} strokeWidth="1.3" />

      {/* the shoulders: the trigger shapes, then the bumpers over them */}
      {[geo.zl, geo.zr].map((d, i) => (
        <path key={i} d={d} fill={`url(#${id("shoulder")})`} stroke="rgba(255,255,255,0.12)" strokeWidth="1" />
      ))}
      {[geo.l1, geo.r1].map((b, i) => (
        <rect key={i} {...bumperRect(b)} transform={turn(b)} fill={`url(#${id("shoulder")})`} stroke="rgba(255,255,255,0.14)" strokeWidth="1" />
      ))}

      {geo.lightbar && <rect x={geo.lightbar.x} y={geo.lightbar.y} width={geo.lightbar.w} height={geo.lightbar.h} rx={geo.lightbar.r} className="pa-lightbar" />}
      <rect x={t.x} y={t.y} width={t.w} height={t.h} rx={t.r} fill={`url(#${id("pad")})`} stroke="rgba(155,140,255,0.34)" strokeWidth="1.1" />

      {/* d-pad */}
      <path d={plus(geo.dpad, DPAD_ARM, 3)} fill="rgba(255,255,255,0.12)" stroke="rgba(255,255,255,0.12)" strokeWidth="7" strokeLinejoin="round" />
      <path d={plus(geo.dpad, DPAD_ARM, 3)} fill="#1f252e" stroke="#1f252e" strokeWidth="5" strokeLinejoin="round" />

      {face.map(([x, y], i) => (
        <circle key={i} cx={x} cy={y} r={FACE_R} fill={`url(#${id("btn")})`} stroke="rgba(255,255,255,0.12)" strokeWidth="1" />
      ))}

      {[geo.create, geo.options].map(([x, y], i) => (
        <circle key={i} cx={x} cy={y} r={8} fill={`url(#${id("btn")})`} stroke="rgba(255,255,255,0.12)" strokeWidth="1" />
      ))}
      <circle cx={geo.home[0]} cy={geo.home[1]} r={9} fill={`url(#${id("btn")})`} stroke="rgba(255,255,255,0.14)" strokeWidth="1" />

      {[geo.sticks.l, geo.sticks.r].map(([x, y], i) => (
        <g key={i}>
          <circle cx={x} cy={y} r={STICK_WELL + 2.5} fill="rgba(255,255,255,0.05)" />
          <circle cx={x} cy={y} r={STICK_WELL} fill={`url(#${id("well")})`} stroke="rgba(0,0,0,0.6)" strokeWidth="1" />
          <circle cx={x} cy={y} r={STICK_WELL - 5} fill="none" stroke="rgba(255,255,255,0.045)" strokeWidth="1" />
        </g>
      ))}
    </svg>
  );
});

// --- the live layer: what lights up and moves; its elements are updated by `paint`, React draws it once ------------------------

const Text = ({ x, y, className, children }: { x: number; y: number; className: string; children: string }) => (
  <text x={x} y={y} className={className} textAnchor="middle" dominantBaseline="central">
    {children}
  </text>
);

const Over = memo(function Over({
  geo,
  shape,
  layout,
  threshold,
  caption,
}: {
  geo: Geo;
  shape: ArtShape;
  layout: Layout;
  threshold: number;
  caption: string | null;
}) {
  const id = (n: string) => `pa-${shape}-${n}`;
  const label = (b: PadButton) => switchLabel(b, layout);
  const [dx, dy] = geo.dpad;
  const [fx, fy] = geo.face;
  const t = geo.touch;
  const tickY = geo.trigBottom - thresholdLevel(threshold) * (geo.trigBottom - geo.trigTop);
  const trigH = geo.trigBottom - geo.trigTop;

  const trigger = (b: "l2" | "r2", d: string, cx: number) => (
    <g data-k={`b:${b}`} className="pa-btn">
      <clipPath id={id(`trig-${b}`)}>
        <path d={d} />
      </clipPath>
      <g clipPath={`url(#${id(`trig-${b}`)})`}>
        <rect data-k={`f:${b}`} className="pa-level" fill={`url(#${id("level")})`} x={0} y={geo.trigTop} width={VIEW.w} height={trigH} />
        <line className="pa-tick" x1={0} x2={VIEW.w} y1={tickY} y2={tickY} />
      </g>
      <path className="pa-lit pa-ring" d={d} />
      <Text x={cx} y={geo.trigTop + trigH * 0.5} className="pa-label pa-key">
        {label(b)}
      </Text>
    </g>
  );

  const bumper = (b: "l1" | "r1", bp: Bumper) => (
    <g data-k={`b:${b}`} className="pa-btn" transform={turn(bp)}>
      <rect className="pa-lit" {...bumperRect(bp)} />
      <Text x={bp.cx} y={bp.cy + 0.5} className="pa-label pa-key">
        {label(b)}
      </Text>
    </g>
  );

  const arm = (d: Direction, x: number, y: number, glyph: string) => (
    <g key={d} data-k={`d:${d}`} className="pa-btn">
      <rect className="pa-lit" x={x} y={y} width={DPAD_ARM} height={DPAD_ARM} rx={4} />
      <path className="pa-glyph" d={glyph} />
    </g>
  );

  const face = (b: PadButton, x: number, y: number) => (
    <g key={b} data-k={`b:${b}`} className="pa-btn">
      <circle className="pa-lit" cx={x} cy={y} r={FACE_R} />
      <Text x={x} y={y + 0.5} className="pa-label pa-face">
        {label(b)}
      </Text>
    </g>
  );

  const small = (b: PadButton, [x, y]: Pt) => (
    <g key={b} data-k={`b:${b}`} className="pa-btn">
      <circle className="pa-lit" cx={x} cy={y} r={8} />
      <Text x={x} y={y + 0.5} className="pa-label pa-sign">
        {label(b)}
      </Text>
    </g>
  );

  const stick = (b: "l3" | "r3", [x, y]: Pt) => (
    <g key={b} data-k={`b:${b}`} className="pa-btn">
      <g data-k={`c:${b}`} className="pa-cap" transform={`translate(${x} ${y})`}>
        <circle className="pa-cap-base" r={STICK_CAP} />
        <circle className="pa-cap-dish" r={STICK_CAP - 5.5} />
        <circle className="pa-lit pa-cap-click" r={STICK_CAP + 2.5} />
        <circle className="pa-lit pa-cap-fill" r={STICK_CAP} />
        <Text x={0} y={0.5} className="pa-label pa-cap-label">
          {label(b)}
        </Text>
      </g>
    </g>
  );

  return (
    <svg className="pa-over" viewBox={VB} aria-hidden="true" focusable="false">
      <defs>
        <linearGradient id={id("level")} x1="0" y1="1" x2="0" y2="0">
          <stop offset="0" stopColor="#2ee6d6" stopOpacity="0.55" />
          <stop offset="1" stopColor="#2ee6d6" stopOpacity="0.85" />
        </linearGradient>
        <clipPath id={id("touch")}>
          <rect x={t.x} y={t.y} width={t.w} height={t.h} rx={t.r} />
        </clipPath>
      </defs>
      <g className="pa-motion" data-k="motion">
        {AXES.map((axis) => (
          <g key={axis}>
            {ARCS[axis].map((s, i) => (
              <path key={i} className="pa-track" d={arcTrack(s)} />
            ))}
            <g data-k={`m:${axis}`} className="pa-turn">
              <path data-k={`m:${axis}:line`} className="pa-turn-line" />
              <path data-k={`m:${axis}:head`} className="pa-turn-head" />
              <Text x={LABELS[axis][0]} y={LABELS[axis][1]} className="pa-turn-label">
                {LABELS[axis][2]}
              </Text>
            </g>
          </g>
        ))}
      </g>
      <g className="pa-main">
        {trigger("l2", geo.zl, 106)}
        {trigger("r2", geo.zr, VIEW.w - 106)}
        {bumper("l1", geo.l1)}
        {bumper("r1", geo.r1)}

        <g data-k="b:touchpad" className="pa-btn">
          <rect className="pa-lit pa-pad-click" x={t.x} y={t.y} width={t.w} height={t.h} rx={t.r} />
          <Text x={t.x + t.w / 2} y={t.y + t.h - 6.5} className="pa-label pa-capture">
            {label("touchpad").toUpperCase()}
          </Text>
          <g clipPath={`url(#${id("touch")})`}>
            <g data-k="arrow" className="pa-arrow">
              <line data-k="arrow:line" x1={0} y1={0} x2={0} y2={0} />
              <polygon data-k="arrow:head" points="0,0 0,0 0,0" />
            </g>
            <g data-k="finger:1" className="pa-finger pa-finger-2">
              <circle r={4.5} />
            </g>
            <g data-k="finger:0" className="pa-finger pa-finger-1">
              <circle className="pa-finger-halo" r={7.5} />
              <circle r={4.2} />
            </g>
          </g>
        </g>

        {arm("up", dx - DPAD_ARM / 2, dy - DPAD_ARM * 1.5, `M${dx - 3.5} ${dy - 17}L${dx} ${dy - 22}L${dx + 3.5} ${dy - 17}`)}
        {arm("down", dx - DPAD_ARM / 2, dy + DPAD_ARM / 2, `M${dx - 3.5} ${dy + 17}L${dx} ${dy + 22}L${dx + 3.5} ${dy + 17}`)}
        {arm("left", dx - DPAD_ARM * 1.5, dy - DPAD_ARM / 2, `M${dx - 17} ${dy - 3.5}L${dx - 22} ${dy}L${dx - 17} ${dy + 3.5}`)}
        {arm("right", dx + DPAD_ARM / 2, dy - DPAD_ARM / 2, `M${dx + 17} ${dy - 3.5}L${dx + 22} ${dy}L${dx + 17} ${dy + 3.5}`)}

        {face("triangle", fx, fy - 22)}
        {face("cross", fx, fy + 22)}
        {face("square", fx - 22, fy)}
        {face("circle", fx + 22, fy)}

        {small("create", geo.create)}
        {small("options", geo.options)}
        <g data-k="b:ps" className="pa-btn">
          <circle className="pa-lit" cx={geo.home[0]} cy={geo.home[1]} r={9} />
          <circle className="pa-home-dot" cx={geo.home[0]} cy={geo.home[1]} r={2.6} />
          <Text x={geo.home[0]} y={geo.home[1] + 18.5} className="pa-label pa-small">
            {label("ps").toUpperCase()}
          </Text>
        </g>

        {stick("l3", geo.sticks.l)}
        {stick("r3", geo.sticks.r)}
      </g>

      {caption && (
        <g className="pa-caption">
          <rect x={VIEW.w / 2 - 70} y={VIEW.h / 2 - 22} width={140} height={32} rx={16} />
          <Text x={VIEW.w / 2} y={VIEW.h / 2 - 5.5} className="pa-caption-text">
            {caption}
          </Text>
        </g>
      )}
    </svg>
  );
});

// --- painting a frame ------------------------------------------------------------------------------------------------------------

/** `now` is the time of the frame in ms (the animation frame's): the smoothing of the motion needs the time between two frames. */
type Painter = (state: PadFrameState, now: number) => void;

/** `-0.0` and `0.0` are the same lean. */
const tenth = (v: number): number => Math.round(v * 10) / 10 || 0;

/**
 * Finds the live elements once and returns a function that writes a frame into them, touching only what changed since the last one.
 * `tilt` lets the drawing lean with the attitude of the pad; the turning arrows are drawn either way.
 */
function painter(root: HTMLElement, geo: Geo, ds4: boolean, tilt: boolean): Painter {
  const els = new Map<string, SVGElement>();
  for (const el of root.querySelectorAll<SVGElement>("[data-k]")) els.set(el.dataset.k!, el);
  const last = new Map<string, string>();
  const put = (key: string, value: string, apply: (el: SVGElement, v: string) => void) => {
    const el = els.get(key);
    if (!el || last.get(key) === value) return;
    last.set(key, value);
    apply(el, value);
  };
  const flag = (key: string, on: boolean) => put(key, on ? "1" : "0", (el, v) => el.setAttribute("data-on", v));
  const move = (key: string, x: number, y: number) =>
    put(key, `${x.toFixed(2)} ${y.toFixed(2)}`, (el) => el.setAttribute("transform", `translate(${x.toFixed(2)} ${y.toFixed(2)})`));
  const cap = (b: "l3" | "r3", at: Pt, s: { x: number; y: number }) => {
    const [ox, oy] = capOffset(s);
    put(`c:${b}`, `${ox.toFixed(2)} ${oy.toFixed(2)}`, (el) => ((el as SVGGElement).style.transform = `translate(${(at[0] + ox).toFixed(2)}px, ${(at[1] + oy).toFixed(2)}px)`));
  };
  const trigH = geo.trigBottom - geo.trigTop;
  const level = (b: "l2" | "r2", v: number) =>
    put(`f:${b}`, v.toFixed(3), (el) => ((el as SVGElement).style.transform = `translateY(${((1 - v) * trigH).toFixed(2)}px)`));

  // the motion follows the sample with a lag (the pad's gyro is noisy, the arrows should not flicker)
  const rate: Record<Axis, number> = { yaw: 0, pitch: 0, roll: 0 };
  let leanX = 0;
  let leanY = 0;
  let at = -1;
  const motion = (m: PadFrameState["motion"], now: number) => {
    flag("motion", m !== null);
    if (m) {
      const dt = at < 0 ? Infinity : Math.min(100, now - at);
      at = now;
      for (const axis of AXES) rate[axis] = smooth(rate[axis], m[axis], dt, RATE_TAU);
      leanX = smooth(leanX, tilt ? leanOf(m.pitchAngle) : 0, dt, LEAN_TAU);
      leanY = smooth(leanY, tilt ? leanOf(m.rollAngle) : 0, dt, LEAN_TAU);
    } else {
      at = -1;
      rate.yaw = rate.pitch = rate.roll = leanX = leanY = 0;
    }
    for (const axis of AXES) {
      const level = Math.round(arrowLevel(rate[axis]) * 20) / 20;
      put(`m:${axis}`, level.toFixed(2), (el, v) => ((el as SVGElement).style.opacity = v));
      if (level === 0) continue;
      let line = "";
      let head = "";
      for (const spec of ARCS[axis]) {
        const a = arcArrow(spec, arrowDir(rate[axis], spec.fwd) as 1 | -1, level);
        line += a.line;
        head += a.head;
      }
      put(`m:${axis}:line`, line, (el, v) => el.setAttribute("d", v));
      put(`m:${axis}:head`, head, (el, v) => el.setAttribute("d", v));
    }
    // the front down (+ pitch) leans the top of the drawing away (rotateX +), the right side down (+ roll) leans its right side away (rotateY +)
    const [lx, ly] = [tenth(leanX), tenth(leanY)];
    put("tilt", `${lx} ${ly}`, (el) => ((el as unknown as HTMLElement).style.transform = lx === 0 && ly === 0 ? "" : `rotateX(${lx}deg) rotateY(${ly}deg)`));
  };

  return (st, now) => {
    for (const b of Object.keys(st.down) as PadButton[]) flag(`b:${b}`, st.down[b]);
    for (const d of Object.keys(st.dpad) as Direction[]) flag(`d:${d}`, st.dpad[d]);
    level("l2", st.l2);
    level("r2", st.r2);
    cap("l3", geo.sticks.l, st.ls);
    cap("r3", geo.sticks.r, st.rs);
    const spots = [touchSpot(st.fingers[0], ds4, geo.touch), touchSpot(st.fingers[1], ds4, geo.touch)];
    for (let i = 0; i < 2; i++) {
      const s = spots[i];
      flag(`finger:${i}`, s !== null);
      if (s) move(`finger:${i}`, s[0], s[1]);
    }
    const arrow = spots[0] ? touchArrow(st.joy, ARROW_MAX) : null;
    flag("arrow", arrow !== null);
    if (arrow && spots[0]) {
      move("arrow", spots[0][0], spots[0][1]);
      put("arrow:line", `${arrow.x.toFixed(2)} ${arrow.y.toFixed(2)}`, (el) => {
        el.setAttribute("x2", arrow.x.toFixed(2));
        el.setAttribute("y2", arrow.y.toFixed(2));
      });
      put("arrow:head", arrow.head, (el, v) => el.setAttribute("points", v));
    }
    motion(st.motion, now);
  };
}

/**
 * The pad as a drawing: a smooth silhouette of the connected controller family (DualSense, Edge, SCUF Omega, DualShock 4), with the
 * name the Switch gives each button on it (it follows the layout setting). Held buttons glow, the d-pad lights from the hat value,
 * the caps follow the sticks and ring when clicked, ZL and ZR fill with the analogue value up to an amber press point, and the
 * touchpad shows the fingers and, in joystick mode, an arrow for what it adds to the stick. Three curved arrows show the pad turning
 * (yaw above the touchpad, roll under the grips, pitch on both grips: strength and length follow the rate, none inside the dead
 * band of `ui/motion.ts`), and the whole drawing leans a few degrees the way the pad is held (the `tilt` preference).
 *
 * It scales to the width of its container (`viewBox` 400 x 280, aspect ratio 400:280) and renders in React only when the
 * controller, the layout or the press point change: the live data never goes through React. `useLive` moves the DOM once per
 * animation frame, whatever the pad's rate, and only the attributes that changed. The body and the control bases are a second,
 * still layer, so a frame never repaints their blurs and gradients.
 */
export function PadDiagram() {
  const info = useStore((s) => s.bridge?.controller ?? null);
  const layout = useStore((s) => s.settings?.mapping.layout ?? "positional");
  const threshold = useStore((s) => s.settings?.mapping.trigger_threshold ?? 30);
  const tilt = useStore((s) => s.ui.tilt);
  const active = useLive((s) => s.live !== null);

  const family = padFamily(info);
  const geo = geoOf(family);
  const shape = artShape(family);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = root.current;
    if (!el) return;
    const paint = painter(el, geo, isDs4(family), tilt);
    let frame = 0;
    const run = (now: number = performance.now()) => {
      frame = 0;
      paint(useLive.getState().live ? padFrameState(useLive.getState().live, threshold) : blankState(), now);
    };
    run();
    // the pad may report at 250 Hz: the DOM is written at most once per display frame, from the newest frame
    const off = useLive.subscribe(() => {
      if (!frame) frame = requestAnimationFrame(run);
    });
    return () => {
      off();
      if (frame) cancelAnimationFrame(frame);
    };
  }, [geo, family, shape, layout, threshold, tilt]);

  const caption = active ? null : info ? "Waiting for the pad" : "No controller";

  return (
    <div ref={root} className="padart" data-idle={!active} data-family={family} role="img" aria-label={`Controller${info ? `: ${info.name}` : ""}, live buttons, sticks and motion`}>
      <div className="pa-tilt" data-k="tilt">
        <Under family={family} geo={geo} shape={shape} />
        <Over geo={geo} shape={shape} layout={layout} threshold={threshold} caption={caption} />
      </div>
    </div>
  );
}
