/** Pad vocabulary shared by the live view: the `ps.buttons` bits, the Switch label under each button and the stick maths. */

export type PadButton =
  | "square" | "cross" | "circle" | "triangle"
  | "l1" | "r1" | "l2" | "r2"
  | "create" | "options" | "l3" | "r3" | "ps" | "touchpad";

/** Bit positions of `LiveFrame.ps.buttons`, in the order of `PadState` (the Python reference's parsers.py). The d-pad is `hat`, not a bit. */
export const PS_BIT: Record<PadButton, number> = {
  square: 0, cross: 1, circle: 2, triangle: 3,
  l1: 4, r1: 5, l2: 6, r2: 7,
  create: 8, options: 9, l3: 10, r3: 11, ps: 12, touchpad: 13,
};

export const isDown = (buttons: number, b: PadButton): boolean => (buttons & (1 << PS_BIT[b])) !== 0;

export function buttonMask(...down: PadButton[]): number {
  return down.reduce((m, b) => m | (1 << PS_BIT[b]), 0);
}

export type Layout = "positional" | "label";

/** What the Switch sees for a PlayStation button (the Python reference's convert.py `map_buttons`): positional keeps the physical place. */
export function switchLabel(b: PadButton, layout: Layout): string {
  switch (b) {
    case "cross": return layout === "label" ? "A" : "B";
    case "circle": return layout === "label" ? "B" : "A";
    case "square": return layout === "label" ? "X" : "Y";
    case "triangle": return layout === "label" ? "Y" : "X";
    case "l1": return "L";
    case "r1": return "R";
    case "l2": return "ZL";
    case "r2": return "ZR";
    case "create": return "−";
    case "options": return "+";
    case "l3": return "LS";
    case "r3": return "RS";
    case "ps": return "Home";
    case "touchpad": return "Capture";
  }
}

export type Direction = "up" | "right" | "down" | "left";

/** The hat value (0 = north, clockwise, 8 = neutral) as the directions held. */
export function hatDirections(hat: number): Direction[] {
  if (hat < 0 || hat > 7) return [];
  const table: Direction[][] = [["up"], ["up", "right"], ["right"], ["down", "right"], ["down"], ["down", "left"], ["left"], ["up", "left"]];
  return table[hat];
}

/** A PlayStation stick byte (0..255, 128 centre) as -1..1, exact at 0, 128 and 255 (the Python reference's convert.py `_axis`). */
export const axisUnit = (v: number): number => (v >= 128 ? (v - 128) / 127 : (v - 128) / 128);

/** The stick as a point of the unit circle with y up, the corner of the square range clamped to the circle. */
export function psStick(x: number, y: number): { x: number; y: number } {
  let nx = axisUnit(x);
  let ny = 0 - axisUnit(y); // not -x: a centred stick must give +0
  const m2 = nx * nx + ny * ny;
  if (m2 > 1) {
    const k = 1 / Math.sqrt(m2);
    nx *= k;
    ny *= k;
  }
  return { x: nx, y: ny };
}

/** The 12-bit Switch stick (centre 2048, +-1792 to the edge, up = larger) as -1..1. */
export const switchStick = (x: number, y: number): { x: number; y: number } => ({ x: (x - 2048) / 1792, y: (y - 2048) / 1792 });

export const GYRO_LSB_PER_DPS = 13371 / 936;
export const ACCEL_LSB_PER_G = 4096;
export const gyroDps = (raw: number): number => raw / GYRO_LSB_PER_DPS;
export const accelG = (raw: number): number => raw / ACCEL_LSB_PER_G;
