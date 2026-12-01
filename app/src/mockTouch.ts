import type { TouchCfg, TouchLive, TouchPoint } from "./api";
import { curveAt, PAD_H, PAD_W, V_REF } from "./ui/touchCurve";

/**
 * The fake backend's finger: what the touchpad of the fake pad does and what `bridge-core::touch` makes of it, so the settings
 * card and the live preview work with no hardware (docs/V2-DESIGN.md section 6.5, "Mock backend").
 *
 * The finger is a script of swipes at different speeds (so the operating point travels along the curve), or a finger the person
 * drags on the touchpad box of the live view (`touchAt`, which wins over the script). Each `step` measures the finger's velocity,
 * smooths it, applies the deadzone, the curve and the max deflection, and lets the output decay when the finger lifts: the
 * algorithm of design section 6.2, at the 30 Hz of the live events instead of the pad's 250 Hz.
 */

interface Swipe {
  /** Unit direction on the pad, y down. */
  dir: [number, number];
  /** Peak speed in pad widths per second, reached half-way. */
  peak: number;
  /** Seconds. */
  length: number;
}

/** The pause between two swipes (the finger is up): the release decay shows. */
const PAUSE = 0.6;
const SCRIPT: Swipe[] = [
  { dir: [1, 0], peak: 1.5, length: 0.9 },
  { dir: [-1, 0], peak: 0.6, length: 1.2 },
  { dir: [0.8, -0.6], peak: 1, length: 0.9 },
  { dir: [0, 1], peak: 0.5, length: 0.9 },
];
const CYCLE = SCRIPT.reduce((n, s) => n + s.length + PAUSE, 0);
/** The centre of every swipe, in pad widths (y too): the middle of the pad. */
const CENTRE: [number, number] = [0.5, PAD_H / PAD_W / 2];

/** Where the script's finger is at second `t`, in pad widths (x 0..1, y 0..0.5625), or null while it is lifted. */
export function scriptFinger(t: number): [number, number] | null {
  let at = ((t % CYCLE) + CYCLE) % CYCLE;
  for (const s of SCRIPT) {
    if (at < s.length) {
      // speed = peak * sin(pi * tau / length): the distance is the integral, centred on the middle of the pad
      const total = (2 * s.peak * s.length) / Math.PI;
      const gone = ((s.peak * s.length) / Math.PI) * (1 - Math.cos((Math.PI * at) / s.length));
      return [CENTRE[0] + s.dir[0] * (gone - total / 2), CENTRE[1] + s.dir[1] * (gone - total / 2)];
    }
    at -= s.length + PAUSE;
    if (at < 0) return null;
  }
  return null;
}

export interface TouchFrame {
  points: [TouchPoint, TouchPoint];
  /** The touch contribution to the target stick (up = +y), 0 when nothing happens or the mode is default. */
  out: [number, number];
  /** What the live event carries: null unless the mode is joystick. */
  live: TouchLive | null;
}

const NONE: TouchPoint = [false, 0, 0, 0];

export class MockTouch {
  /** A finger the person holds on the plot, in 0..1 of the pad's width and height. It wins over the script. */
  private held: [number, number] | null = null;
  /** Whether the script plays when nobody holds the pad. */
  script = true;
  private id = 0;
  private source: "held" | "script" | null = null;
  private last: [number, number] | null = null;
  private v: [number, number] = [0, 0];
  private out: [number, number] = [0, 0];
  private m = 0;
  private c = 0;
  private speed = 0;
  /** The newest result (what a `live` frame carries). */
  frame: TouchFrame = { points: [NONE, NONE], out: [0, 0], live: null };

  /** The person puts a finger down or moves it (`down`), or lifts it; x and y are 0..1 of the pad. */
  touchAt(down: boolean, x: number, y: number): void {
    this.held = down ? [Math.min(1, Math.max(0, x)), Math.min(1, Math.max(0, y))] : null;
  }

  reset(): void {
    this.held = null;
    this.source = null;
    this.last = null;
    this.v = [0, 0];
    this.out = [0, 0];
    [this.m, this.c, this.speed] = [0, 0, 0];
    this.frame = { points: [NONE, NONE], out: [0, 0], live: null };
  }

  /** Advances `dt` seconds to time `t`: moves the finger and runs the joystick. Returns the new frame. */
  step(t: number, dt: number, cfg: TouchCfg): TouchFrame {
    const joystick = cfg.mode === "joystick";
    const scripted = this.script ? scriptFinger(t) : null;
    const source: "held" | "script" | null = this.held ? "held" : scripted ? "script" : null;
    const at: [number, number] | null = this.held ? [this.held[0], (this.held[1] * PAD_H) / PAD_W] : scripted;
    const pos: [number, number] | null = at ? [Math.round(at[0] * PAD_W), Math.round(at[1] * PAD_W)] : null;
    if (source !== this.source) this.id = (this.id + 1) & 0x7f;
    const moving = pos !== null && this.last !== null && source === this.source;
    this.source = source;

    if (pos && moving && this.last) {
      const raw: [number, number] = [(pos[0] - this.last[0]) / PAD_W / dt, (pos[1] - this.last[1]) / PAD_W / dt];
      const a = cfg.smoothing_ms === 0 ? 1 : 1 - Math.exp(-dt / (cfg.smoothing_ms / 1000));
      this.v = [this.v[0] + a * (raw[0] - this.v[0]), this.v[1] + a * (raw[1] - this.v[1])];
    } else {
      this.v = [0, 0];
    }
    this.last = pos;

    if (pos) {
      const s = Math.hypot(this.v[0], this.v[1]);
      const n = (s * cfg.sensitivity) / V_REF;
      const m = n <= cfg.deadzone ? 0 : Math.min((n - cfg.deadzone) / (1 - cfg.deadzone), 1);
      const c = curveAt(cfg.curve, m);
      const mag = c * cfg.max_deflection;
      const flip = cfg.invert_y ? -1 : 1;
      this.out = s > 0 ? [(mag * this.v[0]) / s, (-(this.v[1] / s) * flip * mag)] : [0, 0];
      [this.m, this.c, this.speed] = [m, c, s];
    } else {
      const k = cfg.release_ms === 0 ? 0 : Math.exp(-dt / (cfg.release_ms / 1000));
      const o: [number, number] = [this.out[0] * k, this.out[1] * k];
      this.out = Math.hypot(o[0], o[1]) < 0.002 ? [0, 0] : o;
      [this.m, this.c, this.speed] = [0, 0, 0];
    }

    const out: [number, number] = joystick ? [this.out[0] + 0, this.out[1] + 0] : [0, 0];
    this.frame = {
      points: [pos ? [true, this.id, pos[0], pos[1]] : NONE, NONE],
      out,
      live: joystick ? { out, m: this.m, c: this.c, speed: this.speed } : null,
    };
    return this.frame;
  }
}

/** Joins the touch contribution to the physical stick vector, as `bridge-core::touch::combine` does (up = +y). */
export function combineSticks(phys: [number, number], out: [number, number], how: TouchCfg["combine"]): [number, number] {
  if (out[0] === 0 && out[1] === 0) return phys;
  if (how === "max") return out[0] * out[0] + out[1] * out[1] > phys[0] * phys[0] + phys[1] * phys[1] ? out : phys;
  const v: [number, number] = [phys[0] + out[0], phys[1] + out[1]];
  const len = Math.hypot(v[0], v[1]);
  return len > 1 ? [v[0] / len, v[1] / len] : v;
}

/** The four bytes of a touch point as a DualSense report holds them (`TouchPoint::to_bytes`). */
export function touchBytes(p: TouchPoint): [number, number, number, number] {
  const [active, id, x, y] = p;
  return [(id & 0x7f) | (active ? 0 : 0x80), x & 0xff, ((x >> 8) & 0x0f) | ((y & 0x0f) << 4), (y >> 4) & 0xff];
}
