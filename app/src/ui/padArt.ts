import type { BridgeState, LiveFrame, TouchPoint } from "../api";
import { hatDirections, isDown, psStick, type Direction, type PadButton } from "./pad";
import { motionOf, type Motion } from "./motion";
import { PAD_H, PAD_H_DS4, PAD_W } from "./touchCurve";

/**
 * The maths and the shapes behind the live controller drawing (`components/PadDiagram.tsx`), with no React and no DOM in it:
 * which silhouette the connected controller gets, the outlines and the places of every control, and what a live frame means for
 * each part of the drawing (lit or not, how full a trigger is, where the cap, the fingers and the touchpad arrow are).
 */

// --- which controller ----------------------------------------------------------------------------------------------------

/** `dualsense` and `generic` share the DualSense silhouette; `edge` and `scuf` add the back paddles; `ds4` has its own. */
export type PadFamily = "dualsense" | "edge" | "scuf" | "ds4" | "generic";

export type PadIdentity = Pick<NonNullable<BridgeState["controller"]>, "name" | "vid" | "pid" | "layout">;

const SONY = 0x054c;
const CORSAIR = 0x1b1c;
const PID_EDGE = 0x0df2;

/**
 * The family of the connected controller (docs/CONTROLLERS.md "Supported controllers"). The report layout decides first (a
 * DualShock 4 is `ds4` whatever its VID:PID), then the VID:PID, then the name. `null` (no controller) and an adapter nothing
 * says anything about give `generic`.
 */
export function padFamily(info: PadIdentity | null | undefined): PadFamily {
  if (!info) return "generic";
  if (info.layout === "ds4") return "ds4";
  if (info.vid === SONY && info.pid === PID_EDGE) return "edge";
  if (info.vid === CORSAIR || /scuf|omega/i.test(info.name)) return "scuf";
  if (/dualsense edge/i.test(info.name)) return "edge";
  if (info.vid === SONY) return "dualsense";
  return "generic";
}

/** How many back paddles the family has on each grip (drawn only: the pad reports them as the buttons they copy). */
export const paddlesPerGrip = (f: PadFamily): number => (f === "scuf" ? 2 : f === "edge" ? 1 : 0);

export const isDs4 = (f: PadFamily): boolean => f === "ds4";

// --- paths -----------------------------------------------------------------------------------------------------------------

/** The drawing's box: the shapes sit in 400 x 280, symmetric about x = 200. */
export const VIEW = { w: 400, h: 280 } as const;

const num = (n: number): string => String(Math.round(n * 100) / 100);

/** A path of absolute `M L C Q Z` commands as its mirror image about the vertical middle line of the drawing. */
export function mirrorPath(d: string, width: number = VIEW.w): string {
  return d.replace(/([MLCQZ])([^MLCQZ]*)/g, (_, cmd: string, args: string) => {
    const n = (args.match(/-?\d*\.?\d+/g) ?? []).map(Number);
    const out: string[] = [];
    for (let i = 0; i < n.length; i += 2) out.push(`${num(width - n[i])} ${num(n[i + 1])}`);
    return cmd + out.join(" ");
  });
}

/** One cubic segment: two control points and its end point. */
export type Cubic = readonly [number, number, number, number, number, number];

/**
 * A closed outline that is symmetric about x = 200: the left half is given from the top middle (`start`) down to the bottom middle
 * (the last segment's end), and the right half is its mirror image walked back up.
 */
export function symmetricPath(start: readonly [number, number], left: readonly Cubic[], width: number = VIEW.w): string {
  const m = (x: number) => width - x;
  let d = `M${num(start[0])} ${num(start[1])}`;
  for (const s of left) d += `C${num(s[0])} ${num(s[1])} ${num(s[2])} ${num(s[3])} ${num(s[4])} ${num(s[5])}`;
  for (let i = left.length - 1; i >= 0; i--) {
    const s = left[i];
    const to = i === 0 ? start : [left[i - 1][4], left[i - 1][5]];
    d += `C${num(m(s[2]))} ${num(s[3])} ${num(m(s[0]))} ${num(s[1])} ${num(m(to[0]))} ${num(to[1])}`;
  }
  return d + "Z";
}

// --- shapes --------------------------------------------------------------------------------------------------------------

export interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
  r: number;
}

/** A bumper: a pill of `w` x `h` around (`cx`, `cy`), turned by `rot` degrees. */
export interface Bumper {
  cx: number;
  cy: number;
  w: number;
  h: number;
  rot: number;
}

export interface Geo {
  body: string;
  /** The back paddles that show behind the grip tips, left side only (the right ones are mirrored): the first one of a grip first. */
  paddles: Bumper[];
  touch: Box;
  /** A DualShock 4 has the light bar on the top edge. */
  lightbar: Box | null;
  dpad: readonly [number, number];
  face: readonly [number, number];
  sticks: { l: readonly [number, number]; r: readonly [number, number] };
  home: readonly [number, number];
  create: readonly [number, number];
  options: readonly [number, number];
  zl: string;
  zr: string;
  /** The trigger shapes fill from `trigBottom` up to `trigTop`. */
  trigTop: number;
  trigBottom: number;
  l1: Bumper;
  r1: Bumper;
}

export const STICK_WELL = 27;
export const STICK_CAP = 17;
/** The most the cap moves from the middle of its well at full deflection. */
export const STICK_TRAVEL = 8;
export const FACE_R = 11.5;
export const DPAD_ARM = 20;

export const mirrorBumper = (b: Bumper): Bumper => ({ ...b, cx: VIEW.w - b.cx, rot: -b.rot });

function make(g: Omit<Geo, "zr" | "l1" | "r1">, l1: Bumper): Geo {
  return { ...g, l1, zr: mirrorPath(g.zl), r1: mirrorBumper(l1) };
}

const DUALSENSE: Geo = make(
  {
    body: symmetricPath(
      [200, 54],
      [
        [170, 51, 138, 51, 110, 56],
        [84, 61, 62, 72, 48, 100],
        [32, 132, 12, 178, 17, 214],
        [21, 248, 56, 264, 78, 238],
        [94, 216, 112, 208, 146, 207],
        [166, 207, 182, 208, 200, 208],
      ],
    ),
    paddles: [
      { cx: 35, cy: 257, w: 12, h: 38, rot: 20 },
      { cx: 63, cy: 262, w: 12, h: 36, rot: 8 },
    ],
    touch: { x: 156, y: 62, w: 88, h: 49.5, r: 9 },
    lightbar: null,
    dpad: [104, 108],
    face: [296, 108],
    sticks: { l: [147, 172], r: [253, 172] },
    home: [200, 146],
    create: [135, 78],
    options: [265, 78],
    zl: "M60 42C57 27 66 16 88 12L132 8C145 7 153 14 152 25L150 42Z",
    trigTop: 8,
    trigBottom: 42,
  },
  { cx: 105, cy: 49, w: 96, h: 16, rot: -5 },
);

const DS4: Geo = make(
  {
    body: symmetricPath(
      [200, 52],
      [
        [172, 49, 142, 49, 116, 54],
        [88, 59, 64, 66, 48, 90],
        [28, 120, 4, 196, 12, 230],
        [18, 262, 56, 266, 82, 238],
        [100, 218, 118, 206, 150, 205],
        [168, 205, 184, 206, 200, 206],
      ],
    ),
    paddles: [],
    touch: { x: 152, y: 61, w: 96, h: 47, r: 8 },
    lightbar: { x: 168, y: 55, w: 64, h: 3.5, r: 1.75 },
    dpad: [100, 108],
    face: [300, 108],
    sticks: { l: [150, 174], r: [250, 174] },
    home: [200, 146],
    create: [133, 76],
    options: [267, 76],
    zl: "M58 40C55 25 64 14 86 11L130 7C143 6 152 13 151 24L149 40Z",
    trigTop: 7,
    trigBottom: 40,
  },
  { cx: 104, cy: 48, w: 98, h: 16, rot: -5 },
);

export type ArtShape = "dualsense" | "ds4";

export const artShape = (f: PadFamily): ArtShape => (f === "ds4" ? "ds4" : "dualsense");
export const geoOf = (f: PadFamily): Geo => (f === "ds4" ? DS4 : DUALSENSE);

// --- a live frame --------------------------------------------------------------------------------------------------------

export interface PadFrameState {
  /** Held: the button bit, and for ZL and ZR also an analogue value at or past the press point. */
  down: Record<PadButton, boolean>;
  dpad: Record<Direction, boolean>;
  /** How full the trigger shapes are, 0..1. */
  l2: number;
  r2: number;
  /** Stick positions as -1..1, up = +y. */
  ls: { x: number; y: number };
  rs: { x: number; y: number };
  /** The two fingers in pad units, null while a finger is up. */
  fingers: [TouchPoint | null, TouchPoint | null];
  /** What the touchpad adds to the target stick, null unless the touchpad mode is joystick. */
  joy: [number, number] | null;
  /** The pad's turning and attitude (`ui/motion.ts`), null without a controller or a motion sensor. */
  motion: Motion | null;
}

const BUTTONS: PadButton[] = ["square", "cross", "circle", "triangle", "l1", "r1", "l2", "r2", "create", "options", "l3", "r3", "ps", "touchpad"];
const DIRECTIONS: Direction[] = ["up", "right", "down", "left"];

/** Whether the Switch gets ZL / ZR for this analogue value: the same `>=` as `convert.rs`, so the drawing shows what is sent. */
export const triggerPressed = (analog: number, threshold: number): boolean => analog >= threshold;

export const triggerLevel = (analog: number, bit: boolean): number => (bit ? 1 : Math.min(1, Math.max(0, analog / 255)));

/** Where the press point sits on a trigger shape, 0 (empty) .. 1 (full). */
export const thresholdLevel = (threshold: number): number => Math.min(1, Math.max(0, threshold / 255));

/** No controller: nothing held, sticks centred. */
export function blankState(): PadFrameState {
  return padFrameState(null, 30);
}

/** What one live frame means for the drawing; `threshold` is `mapping.trigger_threshold` (the analogue value that counts as ZL/ZR pressed). */
export function padFrameState(live: LiveFrame | null, threshold: number): PadFrameState {
  const ps = live?.ps;
  const bits = ps?.buttons ?? 0;
  const down = {} as Record<PadButton, boolean>;
  for (const b of BUTTONS) down[b] = isDown(bits, b);
  const l2bit = down.l2;
  const r2bit = down.r2;
  // the rule Rust sends by (`bridge-core` `map_buttons`): `l2 >= threshold`, the threshold being 1..255
  down.l2 = l2bit || triggerPressed(ps?.l2 ?? 0, threshold);
  down.r2 = r2bit || triggerPressed(ps?.r2 ?? 0, threshold);
  const held = hatDirections(ps?.hat ?? 8);
  const dpad = {} as Record<Direction, boolean>;
  for (const d of DIRECTIONS) dpad[d] = held.includes(d);
  const touch = ps?.touch;
  return {
    down,
    dpad,
    l2: triggerLevel(ps?.l2 ?? 0, l2bit),
    r2: triggerLevel(ps?.r2 ?? 0, r2bit),
    ls: psStick(ps?.lx ?? 128, ps?.ly ?? 128),
    rs: psStick(ps?.rx ?? 128, ps?.ry ?? 128),
    fingers: [touch?.[0]?.[0] ? touch[0] : null, touch?.[1]?.[0] ? touch[1] : null],
    joy: live?.touch?.out ?? null,
    motion: motionOf(live?.imu),
  };
}

/** Where a finger is on the drawn touchpad (a margin of `inset` keeps the dot inside the rim), or null while the finger is up. */
export function touchSpot(p: TouchPoint | null, ds4: boolean, box: Box, inset = 5): [number, number] | null {
  if (!p || !p[0]) return null;
  const nx = Math.min(1, Math.max(0, p[2] / PAD_W));
  const ny = Math.min(1, Math.max(0, p[3] / (ds4 ? PAD_H_DS4 : PAD_H)));
  return [box.x + inset + nx * (box.w - 2 * inset), box.y + inset + ny * (box.h - 2 * inset)];
}

export interface Arrow {
  /** The tip, relative to the finger. */
  x: number;
  y: number;
  /** The arrow head as an SVG `points` value, relative to the finger. */
  head: string;
}

/** The arrow the touchpad draws for what it adds to the stick (up = +y; the screen's y is down); null for a push too small to see. */
export function touchArrow(out: readonly [number, number] | null, max: number, headSize = 5): Arrow | null {
  if (!out) return null;
  let [ox, oy] = out;
  const len = Math.hypot(ox, oy);
  if (len < 0.02) return null;
  if (len > 1) {
    ox /= len;
    oy /= len;
  }
  const x = ox * max;
  const y = -oy * max;
  const a = Math.atan2(y, x);
  const p = (t: number): string => `${num(x - headSize * Math.cos(a + t))},${num(y - headSize * Math.sin(a + t))}`;
  return { x, y, head: `${num(x)},${num(y)} ${p(0.5)} ${p(-0.5)}` };
}

/** The cap's place in its well, in drawing units (the stick's up is +y, the screen's is down). */
export const capOffset = (s: { x: number; y: number }): [number, number] => [s.x * STICK_TRAVEL, -s.y * STICK_TRAVEL];
