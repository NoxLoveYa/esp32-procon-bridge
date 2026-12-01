import type { BridgeState, ConfigKeyDef, Settings } from "../api";
import { validateTouchSetting } from "./touchForm";

/**
 * What the Settings section needs that has no React in it: turning typed text into a number, checking a value against the fixed
 * mapping ranges and the ESP32 key table, and the rows of the ESP32 link made from that table. The ESP32 keys come from the
 * schema (`get_config_schema`), never from code here: a key the firmware adds later is one more row and needs no change.
 * Rust checks every value again (`set_settings`); these checks give the answer before anything is sent.
 */

/** The ranges that are not in the schema (docs/APP-DESIGN.md section 7.2): they mirror `Settings` in Rust. */
export const DEADZONE_MAX = 0.9;
export const DEADZONE_STEP = 0.01;
/** The largest value the slider offers: the highest multiple of the step below `DEADZONE_MAX`. */
export const DEADZONE_TOP = 0.89;
export const THRESHOLD_MIN = 0;
export const THRESHOLD_MAX = 255;

export type Parsed = { ok: true; value: number } | { ok: false; error: string };

const INTEGER = /^[+-]?\d+$/;
const DECIMAL = /^[+-]?(\d+([.,]\d*)?|[.,]\d+)$/;

/** Text from a number field as a number. A comma is a decimal point (Windows locales write `0,25`). Whole numbers only when `integer`. */
export function parseNumberText(text: string, integer = false): Parsed {
  const t = text.trim();
  if (t === "") return { ok: false, error: "Enter a number." };
  if (integer) {
    if (!INTEGER.test(t)) return { ok: false, error: "Enter a whole number." };
  } else if (!DECIMAL.test(t)) {
    return { ok: false, error: "Enter a number." };
  }
  const value = Number(t.replace(",", "."));
  return Number.isFinite(value) ? { ok: true, value } : { ok: false, error: "Enter a number." };
}

/** `054C:0CE6` or `0x054c:0x0ce6` as the two 16-bit ids; an empty text is "no override" (`null`). */
export function parseVidPid(text: string): { ok: true; value: [number, number] | null } | { ok: false; error: string } {
  const t = text.trim();
  if (t === "") return { ok: true, value: null };
  const m = /^(?:0x)?([0-9a-f]{1,4})\s*[:,\s]\s*(?:0x)?([0-9a-f]{1,4})$/i.exec(t);
  if (!m) return { ok: false, error: "Write the USB id as VID:PID, for example 054C:0CE6." };
  return { ok: true, value: [parseInt(m[1], 16), parseInt(m[2], 16)] };
}

const isInt = (v: unknown): v is number => typeof v === "number" && Number.isInteger(v);
const isU16 = (v: unknown): v is number => isInt(v) && v >= 0 && v <= 0xffff;

/** The sentence for the range of a key: "from 1 to 100", or the options. */
export function rangeText(def: ConfigKeyDef): string {
  return def.options.length > 0 ? `one of ${def.options.map(([, label]) => label).join(", ")}` : `a whole number from ${def.min} to ${def.max}`;
}

/**
 * Checks one edit by its path in `Settings`. Returns the sentence of what is wrong, or null when the value is fine.
 * `esp.<name>` set to `undefined` is "back to the firmware default" and is always fine for a known key.
 */
export function validateSetting(path: string, value: unknown, schema: readonly ConfigKeyDef[]): string | null {
  // the touchpad's ranges and sentences are Rust's (`ui/touchForm.ts`)
  if (path === "mapping.touchpad" || path.startsWith("mapping.touchpad.")) return validateTouchSetting(path, value);
  switch (path) {
    case "mapping.layout":
      return value === "positional" || value === "label" ? null : "The layout must be positional or label.";
    case "mapping.deadzone":
      return typeof value === "number" && Number.isFinite(value) && value >= 0 && value < DEADZONE_MAX ? null : `The deadzone must be at least 0 and below ${DEADZONE_MAX}.`;
    case "mapping.trigger_threshold":
      return isInt(value) && value >= THRESHOLD_MIN && value <= THRESHOLD_MAX ? null : `The trigger threshold must be a whole number from ${THRESHOLD_MIN} to ${THRESHOLD_MAX}.`;
    case "mapping.rumble":
      return typeof value === "boolean" ? null : "Rumble must be on or off.";
    case "devices.port":
    case "devices.pad":
      return value === null || typeof value === "string" ? null : "Choose a device from the list.";
    case "devices.format":
      return value === null || value === "dualsense" || value === "ds4" ? null : "The controller layout must be dualsense or ds4.";
    case "devices.vidpid":
      return value === null || (Array.isArray(value) && value.length === 2 && isU16(value[0]) && isU16(value[1])) ? null : "The USB id needs a VID and a PID from 0000 to FFFF.";
  }
  if (path.startsWith("esp.")) {
    const name = path.slice(4);
    const def = schema.find((k) => k.name === name);
    if (!def) return `${name} is not an ESP32 setting.`;
    if (value === undefined) return null;
    if (!isInt(value) || value < def.min || value > def.max) return `${def.label} must be ${rangeText(def)}.`;
    if (def.options.length > 0 && !def.options.some(([v]) => v === value)) return `${def.label} must be ${rangeText(def)}.`;
    return null;
  }
  return null;
}

export type Reply = BridgeState["config"][number]["reply"];

/** The label of a value of a key: the option's label, else the number. */
export function valueLabel(def: ConfigKeyDef, value: number): string {
  return def.options.find(([v]) => v === value)?.[1] ?? String(value);
}

export function replyText(reply: Reply): string {
  switch (reply) {
    case "applied": return "applied";
    case "rejected": return "rejected by the ESP32";
    case "no-reply": return "no reply (older firmware?)";
    default: return "not sent yet";
  }
}

/** When a change takes effect, from `ConfigKeyDef.applies`. */
export function appliesText(applies: ConfigKeyDef["applies"]): string {
  switch (applies) {
    case "immediately": return "Applies at once.";
    case "next-connection": return "Applies the next time the ESP32 connects to the Switch.";
    case "immediately-if-possible": return "Applies at once when the Switch connection allows it, else on the next connection.";
  }
}

export interface EspRow {
  def: ConfigKeyDef;
  /** The value the user set, or null: the firmware keeps its own default. */
  set: number | null;
  /** The value the ESP32 says it uses (from STATS), null when not connected. */
  reported: number | null;
  reply: Reply;
}

/** One row per key of the schema, in the schema's order, joined with what the user set and what the bridge reports. */
export function espRows(schema: readonly ConfigKeyDef[], settings: Pick<Settings, "esp">, config: BridgeState["config"] | undefined): EspRow[] {
  return schema.map((def) => {
    const c = config?.find((x) => x.key === def.name);
    const set = settings.esp[def.name];
    return { def, set: set === undefined ? null : set, reported: c?.reported ?? null, reply: set === undefined ? null : (c?.reply ?? null) };
  });
}

/** The line under a row: what is in force. "Firmware default" when unset, with the value the ESP32 reports when known. */
export function currentText(row: EspRow): string {
  if (row.set === null) return row.reported === null ? "Firmware default" : `Firmware default: ${valueLabel(row.def, row.reported)}`;
  return `Set to ${valueLabel(row.def, row.set)}`;
}
