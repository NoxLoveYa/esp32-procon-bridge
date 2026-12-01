const hex4 = (n: number) => n.toString(16).toUpperCase().padStart(4, "0");

/** `054C:0CE6`: the way the docs write a USB id. */
export const vidpid = (vid: number, pid: number): string => `${hex4(vid)}:${hex4(pid)}`;

/** A number with fixed decimals, or `n/a` for a missing value (the Python `--latency` lines say `n/a`). */
export const num = (v: number | null | undefined, digits = 2): string => (v === null || v === undefined || !Number.isFinite(v) ? "n/a" : v.toFixed(digits));

export const ms = (v: number | null | undefined, digits = 2): string => (v === null || v === undefined ? "n/a" : `${num(v, digits)} ms`);

export const busName = (bus: "usb" | "bluetooth"): string => (bus === "usb" ? "USB" : "Bluetooth");

/** Degrees per second with a sign, one decimal; `+0.0` never shows as `-0.0`. */
export const dps = (v: number): string => {
  const r = Math.round(v * 10) / 10;
  return `${r > 0 ? "+" : ""}${(r === 0 ? 0 : r).toFixed(1)}`;
};

export const g3 = (v: number): string => {
  const r = Math.round(v * 1000) / 1000;
  return `${r > 0 ? "+" : ""}${(r === 0 ? 0 : r).toFixed(3)}`;
};

/** A hex string as its bytes, two digits each (`"01ff"` is `["01", "ff"]`); a trailing odd digit is dropped. */
export const hexBytes = (hex: string): string[] => hex.match(/.{2}/g) ?? [];

/** Which bytes of `next` differ from `prev` (all false without a previous report; bytes past the old length count as changed). */
export function diffHex(prev: string | null, next: string): boolean[] {
  const a = prev === null ? null : hexBytes(prev);
  return hexBytes(next).map((b, i) => a !== null && a[i] !== b);
}

/** The time of day of a log line (`t` is epoch milliseconds). */
export function clock(t: number): string {
  const d = new Date(t);
  const p = (n: number, w = 2) => String(n).padStart(w, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`;
}
