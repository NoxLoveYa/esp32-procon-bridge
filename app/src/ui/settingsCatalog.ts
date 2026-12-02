import type { ConfigKeyDef, TouchCfg, TouchCurve } from "../api";
import { ESP_KEYS } from "./profile";

/**
 * What the settings drawer is made of, as data with no React in it: the seven groups, one entry per setting with its plain label, its
 * one-line help and the words people may search with (the old names stay in the keywords), the search filter, the "Show advanced"
 * filter, and the small conversions the controls need (the trigger press point in %, the one "Touchpad does" choice).
 */

export type GroupId = "controls" | "touchpad" | "finetune" | "switch" | "connection" | "hardware" | "app";

export interface GroupDef {
  id: GroupId;
  title: string;
  /** An Advanced group is hidden until "Show advanced" is on. */
  advanced: boolean;
  /** Open on a first run. */
  open: boolean;
}

export const GROUPS: readonly GroupDef[] = [
  { id: "controls", title: "Controls", advanced: false, open: true },
  { id: "touchpad", title: "Touchpad", advanced: false, open: true },
  { id: "finetune", title: "Touchpad fine-tune", advanced: true, open: false },
  { id: "switch", title: "Switch & pairing", advanced: false, open: false },
  { id: "connection", title: "Connection", advanced: true, open: false },
  { id: "hardware", title: "Hardware", advanced: true, open: false },
  { id: "app", title: "App", advanced: false, open: false },
];

export const groupDef = (id: GroupId): GroupDef => GROUPS.find((g) => g.id === id)!;

/** `ui.groups` holds only what the person opened or closed; a group never touched is open or closed as `GROUPS` says. */
export const isGroupOpen = (groups: Partial<Record<GroupId, boolean>>, id: GroupId): boolean => groups[id] ?? groupDef(id).open;

/** A condition under which a row means something: the touchpad moves a stick, or the curve has a strength. */
export type Needs = "joystick" | "strength";

export interface SettingDef {
  /** A stable id; the controls and the tests use it. `esp:<name>` is a key the firmware added (made from the schema). */
  id: string;
  group: GroupId;
  label: string;
  help: string;
  /** Other words that find it: the names the app used before, the HID and Switch terms. */
  keywords: readonly string[];
  /** An Advanced row inside a group that is not Advanced. */
  advanced?: boolean;
  needs?: Needs;
}

const s = (id: string, group: GroupId, label: string, help: string, keywords: readonly string[], extra: Partial<SettingDef> = {}): SettingDef => ({
  id,
  group,
  label,
  help,
  keywords,
  ...extra,
});

export const SETTINGS: readonly SettingDef[] = [
  s("layout", "controls", "Face buttons", "By position: Cross is B, like its place. By letter: Cross is A.", ["button layout", "layout", "positional", "label", "switch names", "abxy"]),
  s("deadzone", "controls", "Stick dead zone", "Ignore small moves near the centre.", ["deadzone", "drift"]),
  s("trigger", "controls", "Trigger press point", "How far L2 / R2 go before ZL / ZR count.", ["trigger threshold", "threshold", "l2", "r2", "zl", "zr"]),
  s("rumble", "controls", "Vibration", "Pass the Switch's rumble on to the controller.", ["rumble", "motors", "haptics"]),

  s("tp-does", "touchpad", "Touchpad does", "Slide a finger and the stick follows its speed.", ["mode", "stick", "joystick", "capture button", "left stick", "right stick"]),
  s("tp-response", "touchpad", "Response", "Finger speed → stick push. The dot is your finger now.", ["curve", "response curve", "linear", "power", "straight", "gentle start", "s-curve", "custom"], { needs: "joystick" }),
  s("tp-sensitivity", "touchpad", "Sensitivity", "1.00× = a swipe across the pad in 0.65 s.", ["speed"], { needs: "joystick" }),

  s("tp-strength", "finetune", "Curve strength", "Higher starts gentler.", ["exponent", "steepness", "power"], { needs: "strength" }),
  s("tp-deadzone", "finetune", "Ignore slow slides", "Speeds below this do nothing, so a resting finger does not drift.", ["deadzone", "dead zone", "drift"], { needs: "joystick" }),
  s("tp-max", "finetune", "Max stick push", "The farthest the touchpad can push the stick.", ["max deflection", "deflection", "limit"], { needs: "joystick" }),
  s("tp-smoothing", "finetune", "Smoothing", "Steadier but slower to react. 0 is off.", ["smooth", "filter"], { needs: "joystick" }),
  s("tp-glide", "finetune", "Glide after lift", "The stick eases back to the centre over this time.", ["release", "ease"], { needs: "joystick" }),
  s("tp-mix", "finetune", "Mix with the real stick", "Add: both add up. Stronger wins: whichever is pushed harder.", ["combine", "add", "max"], { needs: "joystick" }),
  s("tp-invert", "finetune", "Invert up/down", "Sliding up moves the stick down.", ["invert y", "inverted", "flip"], { needs: "joystick" }),
  s("tp-press", "finetune", "Touchpad press", "What a press of the pad does.", ["click", "capture", "stick press"], { needs: "joystick" }),

  s("pairing", "switch", "Pair a new Switch", "Forgets this Switch. Then open Controllers › Change Grip/Order on the new one.", ["pair", "pairing", "player", "lights", "led", "connect", "forget"]),

  s("profile", "connection", "Connection profile", "How the board talks to the Switch.", ["latency", "battery", "power", "preset", "lowest latency", "battery saver", "custom"]),
  s("gap", "connection", "Send interval", "Shortest time between two reports, in ms. Also called report gap.", ["gap", "report gap", "interval", "ms"]),
  s("mode", "connection", "Send timing", "A steady rhythm, or one report per controller report. Also called send mode.", ["send mode", "mode", "cadence", "fixed cadence", "on arrival", "steady rhythm"]),
  s("gyro", "connection", "Gyro speed fix", "Keeps the turn speed right when reports come slower than 15 ms. Also called gyro scaling.", ["gyro scaling", "gyro", "motion", "imu"]),
  s("sniff", "connection", "Bluetooth power saving", "Off: lowest latency. Auto: saves power only when the Switch needs the air time. On: always saves power, adds delay.", ["sniff", "power saving", "bluetooth"]),
  s("reset-board", "connection", "Reset the board", "Clears what you set; the board uses its own defaults.", ["reset", "defaults", "esp32", "clear"]),

  s("port", "hardware", "ESP32 port", "Automatic uses the board it found last time, or the only one plugged in.", ["com", "serial", "usb", "esp32 port"]),
  s("pad", "hardware", "Controller", "With several controllers, the one to read.", ["hid", "device", "gamepad", "dualsense"]),
  s("vidpid", "hardware", "USB id override", "For a controller or adapter the app does not know. Empty: automatic.", ["vid", "pid", "usb id", "vid:pid"]),
  s("format", "hardware", "Report format", "How to read the reports of an unknown adapter. Automatic works it out.", ["report layout", "layout", "dualsense", "dualshock", "ds4"]),
  s("board", "hardware", "Board type", "Which ESP32 board you have. Automatic uses what the firmware or the chip says.", ["board", "chip", "detect board", "esp32", "devkit", "flash"]),
  s("diagnostics", "hardware", "Controller diagnostics", "The last report from the controller as hex, and the motion sensor values, for adapters the app does not know yet.", ["raw report", "hex", "hid", "imu", "gyro", "accel", "debug"]),

  s("startup", "app", "Start with Windows", "Starts in the tray, without the window.", ["autostart", "launch", "login", "boot", "windows startup"]),
  s("autobridge", "app", "Start the bridge when the app starts", "Starts streaming as soon as the app runs, also from the tray.", ["auto start", "automatically", "autostart bridge"]),
  s("tray", "app", "Keep running in the tray when closed", "Closing keeps the bridge running. Quit from the tray icon.", ["minimize", "close to tray", "background"]),
  s("measure", "app", "Measure latency while the window is hidden", "Sends a ping every 100 ms also while the window is hidden.", ["background", "ping", "keep measuring"], { advanced: true }),
];

/**
 * The catalog for the keys this schema has: the fixed entries, plus one `esp:<name>` row in Connection for every key the app has no plain
 * name for (a key the firmware adds later is one more row and needs no change here).
 */
export function buildCatalog(schema: readonly ConfigKeyDef[]): SettingDef[] {
  const extra = schema.filter((d) => !(ESP_KEYS as readonly string[]).includes(d.name)).map((d) => s(`esp:${d.name}`, "connection", d.label, d.help, [d.name]));
  return [...SETTINGS, ...extra];
}

export interface FilterContext {
  query: string;
  showAdvanced: boolean;
  /** The touchpad moves a stick. */
  joystick: boolean;
  /** The curve is Gentle start or S-curve: it has a strength. */
  strength: boolean;
}

export interface FilterResult {
  /** The ids that show. */
  ids: Set<string>;
  /** The groups with at least one row, in drawer order. */
  groups: GroupId[];
  /** Matches that "Show advanced" being off keeps out of sight (only counted while searching). */
  hiddenAdvanced: number;
}

const words = (text: string): string[] => text.toLowerCase().split(/[^\p{L}\p{N}.:%×]+/u).filter(Boolean);

/** Every word of the query is part of a word in the label, the help or a keyword (`gyr` finds Gyro). An empty query matches all. */
export function matchesQuery(def: SettingDef, query: string): boolean {
  const q = words(query);
  if (q.length === 0) return true;
  const hay = words(`${def.label} ${def.help} ${def.keywords.join(" ")}`);
  return q.every((w) => hay.some((h) => h.includes(w)));
}

const needsMet = (def: SettingDef, ctx: FilterContext): boolean => (def.needs === "joystick" ? ctx.joystick : def.needs === "strength" ? ctx.joystick && ctx.strength : true);

/**
 * Which rows and groups the drawer shows: a row shows when its condition holds, it is not Advanced (or Show advanced is on) and it
 * matches the search. A group shows when it has a row.
 */
export function filterCatalog(catalog: readonly SettingDef[], ctx: FilterContext): FilterResult {
  const ids = new Set<string>();
  const groups = new Set<GroupId>();
  let hiddenAdvanced = 0;
  for (const def of catalog) {
    if (!needsMet(def, ctx) || !matchesQuery(def, ctx.query)) continue;
    if (!ctx.showAdvanced && (groupDef(def.group).advanced || def.advanced)) {
      hiddenAdvanced++;
      continue;
    }
    ids.add(def.id);
    groups.add(def.group);
  }
  return { ids, groups: GROUPS.filter((g) => groups.has(g.id)).map((g) => g.id), hiddenAdvanced: ctx.query.trim() === "" ? 0 : hiddenAdvanced };
}

// --- the conversions of the controls ----------------------------------------------------------------------------------------------

/**
 * The trigger press point is stored as the HID byte 1..255 (0 is refused) and shown as a percentage of the pull. The slider runs over
 * the byte itself, so this is only the text it shows and says: a percentage cannot be turned back into a byte without drift (30 % of
 * 255 is 76.5), and the default 30 is 11.76 %. A byte that is not 0 never reads "0 %", which is the value that is refused.
 */
export const thresholdToPercent = (t: number): number => (t <= 0 ? 0 : Math.max(1, Math.round((t / 255) * 100)));

/** The one "Touchpad does" choice that `mode` and `stick` make together. */
export type TouchDoes = "capture" | "left" | "right";

export const touchDoes = (t: Pick<TouchCfg, "mode" | "stick">): TouchDoes => (t.mode === "default" ? "capture" : t.stick);

/** The edits a choice makes: the mode, and for a stick also which one (Capture button keeps the stick that was set, for the next time). */
export function touchDoesEdits(v: TouchDoes): [string, string][] {
  return v === "capture" ? [["mapping.touchpad.mode", "default"]] : [["mapping.touchpad.mode", "joystick"], ["mapping.touchpad.stick", v]];
}

export const TOUCH_DOES_LABELS: Record<TouchDoes, string> = { capture: "Capture button", left: "Moves left stick", right: "Moves right stick" };

/** The names the response curve presets have in Settings (the maths calls them linear, power, s_curve, custom). */
export const CURVE_NAMES: Record<TouchCurve["kind"], string> = { linear: "Straight", power: "Gentle start", s_curve: "S-curve", custom: "Custom" };
