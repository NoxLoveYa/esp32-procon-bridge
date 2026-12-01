import { useShallow } from "zustand/react/shallow";
import { useLive, useStore } from "../store";
import { hatDirections, isDown, psStick, switchLabel, type Direction, type PadButton } from "../ui/pad";

const DPAD: Record<Direction, { x: number; y: number }> = {
  up: { x: 89, y: 69 },
  down: { x: 89, y: 105 },
  left: { x: 67, y: 87 },
  right: { x: 111, y: 87 },
};

const BODY =
  "M70 44H290Q310 44 318 66L346 168Q352 206 322 208Q298 210 286 190L268 160Q262 150 250 150H110Q98 150 92 160L74 190Q62 210 38 208Q8 206 14 168L42 66Q50 44 70 44Z";

/**
 * The pad as a drawing: every button lights up while it is held, with the name the Switch gives it under or beside it (it
 * follows the layout setting). The d-pad lights from the hat value, the sticks show their position and light when clicked.
 * Only what `useLive` selects here renders again: the buttons, the hat and the four stick bytes.
 */
export function PadDiagram() {
  const v = useLive(
    useShallow((s) => ({
      active: s.live !== null,
      buttons: s.live?.ps.buttons ?? 0,
      hat: s.live?.ps.hat ?? 8,
      lx: s.live?.ps.lx ?? 128,
      ly: s.live?.ps.ly ?? 128,
      rx: s.live?.ps.rx ?? 128,
      ry: s.live?.ps.ry ?? 128,
      l2: s.live?.ps.l2 ?? 0,
      r2: s.live?.ps.r2 ?? 0,
    })),
  );
  const layout = useStore((s) => s.settings?.mapping.layout ?? "positional");
  const threshold = useStore((s) => s.settings?.mapping.trigger_threshold ?? 30);
  const on = (b: PadButton) => isDown(v.buttons, b);
  const dirs = hatDirections(v.hat);
  const label = (b: PadButton) => switchLabel(b, layout);
  const l = psStick(v.lx, v.ly);
  const r = psStick(v.rx, v.ry);

  const shoulder = (b: PadButton, x: number, y: number) => {
    const analog = b === "l2" ? v.l2 : b === "r2" ? v.r2 : 0;
    const lit = on(b) || (analog > 0 && analog >= threshold);
    return (
      <g key={b} className="pd-btn" data-on={lit}>
        <rect x={x} y={y} width={64} height={13} rx={6} />
        <text x={x + 32} y={y + 9.5} className="pd-text">
          {label(b)}
        </text>
      </g>
    );
  };

  const face = (b: PadButton, x: number, y: number, glyph: string, lx: number, ly: number) => (
    <g key={b} className="pd-btn" data-on={on(b)}>
      <circle cx={x} cy={y} r={12} />
      <path d={glyph} transform={`translate(${x} ${y})`} className="pd-glyph" />
      <text x={lx} y={ly} className="pd-label">
        {label(b)}
      </text>
    </g>
  );

  const small = (b: PadButton, x: number, y: number, text: string) => (
    <g key={b} className="pd-btn" data-on={on(b)}>
      <circle cx={x} cy={y} r={8} />
      <text x={x} y={y + 3.5} className="pd-text">
        {text}
      </text>
    </g>
  );

  const stick = (b: PadButton, cx: number, cy: number, p: { x: number; y: number }) => (
    <g key={b} className="pd-btn" data-on={on(b)}>
      <circle cx={cx} cy={cy} r={22} />
      <circle cx={cx + p.x * 11} cy={cy - p.y * 11} r={9} className="pd-cap" />
      <text x={cx} y={cy + 36} className="pd-label">
        {label(b)}
      </text>
    </g>
  );

  return (
    <svg className="pad" data-idle={!v.active} viewBox="0 0 360 226" role="img" aria-label="Controller buttons">
      <path d={BODY} className="pd-body" />
      {shoulder("l2", 62, 4)}
      {shoulder("l1", 62, 21)}
      {shoulder("r2", 234, 4)}
      {shoulder("r1", 234, 21)}

      <g className="pd-dpad">
        {(Object.keys(DPAD) as Direction[]).map((d) => (
          <rect key={d} x={DPAD[d].x} y={DPAD[d].y} width={22} height={22} rx={4} className="pd-btn" data-on={dirs.includes(d)} />
        ))}
        <rect x={89} y={87} width={22} height={22} className="pd-fill" />
      </g>

      {face("triangle", 262, 74, "M0 -5.5L5 3.5H-5Z", 262, 56)}
      {face("cross", 262, 122, "M-4.5 -4.5L4.5 4.5M4.5 -4.5L-4.5 4.5", 262, 147)}
      {face("square", 238, 98, "M-4.5 -4.5H4.5V4.5H-4.5Z", 213, 101.5)}
      {face("circle", 286, 98, "M-4.5 0A4.5 4.5 0 1 0 4.5 0A4.5 4.5 0 1 0 -4.5 0", 311, 101.5)}

      <g className="pd-btn" data-on={on("touchpad")}>
        <rect x={150} y={46} width={60} height={40} rx={7} />
        <text x={180} y={70} className="pd-text">
          {label("touchpad")}
        </text>
      </g>
      {small("create", 136, 60, label("create"))}
      {small("options", 224, 60, label("options"))}
      <g className="pd-btn" data-on={on("ps")}>
        <circle cx={180} cy={118} r={9} />
        <text x={180} y={139} className="pd-label">
          {label("ps")}
        </text>
      </g>

      {stick("l3", 140, 172, l)}
      {stick("r3", 220, 172, r)}
    </svg>
  );
}
