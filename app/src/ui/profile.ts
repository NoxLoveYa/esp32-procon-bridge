import type { BridgeState, ConfigKeyDef, Settings } from "../api";

/**
 * The connection profile of Settings, Connection: a name for which of the four board keys (`gap`, `mode`, `gyro`, `sniff`) the person
 * set. It is not a setting of its own, and the firmware's defaults are never copied into the app: a key nobody set is not in
 * `settings.esp`, so the board's own default applies, now and after a firmware update. It is worked out from the keys that are set,
 * and picking one writes (or removes) the same `esp.<key>` edits as any other change, so `settings.json` says what the person chose.
 *   - Lowest latency: nothing set (the board's own defaults; the power saving of those is Auto since firmware 0.5.1).
 *   - Battery saver: only `sniff: 1` set.
 *   - Custom: any other key set. Picking it is not possible; it appears when it is the case.
 * No React in here.
 */

export type EspKey = "gap" | "mode" | "gyro" | "sniff";
export type EspValues = Record<EspKey, number>;

/**
 * What the firmware does for a key nobody set (`PROCON_CFG_*` in `procon-fw-core` `tunables.rs`, docs/V2-DESIGN.md): gap 6 ms,
 * send mode 1 (on arrival), gyro scaling 2 (always), Bluetooth sniff 2 (auto; 0, off, before firmware 0.5.1, which then reports its
 * own 0 and wins over this). Only for showing the value in force before the board has reported its own: it is never sent.
 */
export const FIRMWARE_DEFAULTS: EspValues = { gap: 6, mode: 1, gyro: 2, sniff: 2 };

export type ProfileId = "lowest" | "battery" | "custom";
export type PresetId = Exclude<ProfileId, "custom">;

/** `set` is what the preset writes: the keys listed. Every other key is removed (the board's default). */
export const PRESETS: Record<PresetId, { label: string; help: string; set: Partial<EspValues> }> = {
  lowest: { label: "Lowest latency", help: "Nothing is set: the board uses its own defaults, the least delay.", set: {} },
  battery: { label: "Battery saver", help: "Bluetooth power saving on, the rest as the board has it: it saves power and adds delay.", set: { sniff: 1 } },
};

export const ESP_KEYS: readonly EspKey[] = ["gap", "mode", "gyro", "sniff"];

/** The plain names of the four keys (the schema's own labels are the engineering names, which stay in the help text and the search). */
export const ESP_LABELS: Record<EspKey, string> = {
  gap: "Send interval",
  mode: "Send timing",
  gyro: "Gyro speed fix",
  sniff: "Bluetooth power saving",
};

/** The plain names of the values of the three keys that have options (the schema's labels are the fallback). */
const ESP_OPTION_LABELS: Partial<Record<EspKey, Record<number, string>>> = {
  mode: { 0: "Steady rhythm", 1: "As input arrives" },
  gyro: { 0: "Off", 1: "Only when slow", 2: "Always" },
  sniff: { 0: "Off", 1: "On", 2: "Auto" },
};

/** Bluetooth power saving is shown as Off, Auto, On: the order of the three choices, not of their numbers (0 off, 1 on, 2 auto). */
export const SNIFF_ORDER: readonly number[] = [0, 2, 1];

/**
 * The choices of the power-saving control: the values the schema lists in the order above (a value the schema has that this app does not
 * know comes last), with their plain labels. A board that lists only 0 and 1 gives two choices.
 */
export function sniffChoices(def: ConfigKeyDef): { value: string; label: string }[] {
  const have = def.options.map(([v]) => v);
  const order = [...SNIFF_ORDER.filter((v) => have.includes(v)), ...have.filter((v) => !SNIFF_ORDER.includes(v))];
  return order.map((v) => ({ value: String(v), label: optionLabel(def, v) }));
}

const isKey = (k: string): k is EspKey => (ESP_KEYS as readonly string[]).includes(k);

/** The name of a key for a sentence: the plain label of the four, else the schema's label of a key added later, else the key itself. */
export function espName(key: string, schema: readonly ConfigKeyDef[] = []): string {
  return isKey(key) ? ESP_LABELS[key] : (schema.find((d) => d.name === key)?.label ?? key);
}

/** The plain label of a value of a key, else the schema's, else the number. */
export function optionLabel(def: ConfigKeyDef, value: number): string {
  return (isKey(def.name) ? ESP_OPTION_LABELS[def.name]?.[value] : undefined) ?? def.options.find(([v]) => v === value)?.[1] ?? String(value);
}

/** The value of each key in force: what the person set, else what the board reports, else the firmware default. */
export function effectiveValues(esp: Settings["esp"], config: BridgeState["config"] | undefined): EspValues {
  const out = { ...FIRMWARE_DEFAULTS };
  for (const k of ESP_KEYS) out[k] = esp[k] ?? config?.find((c) => c.key === k)?.reported ?? FIRMWARE_DEFAULTS[k];
  return out;
}

/** The keys the person set, whatever their value (a key set to the board's default number is still set: "Use board default" clears it). */
export const setKeys = (esp: Settings["esp"]): string[] => Object.keys(esp).filter((k) => esp[k] !== undefined);

/** The value the board reports for a key, or null when it has not (not linked, no reply yet, an older firmware). */
export const reportedValue = (config: BridgeState["config"] | undefined, key: string): number | null => config?.find((c) => c.key === key)?.reported ?? null;

export interface Profile {
  id: ProfileId;
  /**
   * A preset is only assumed while the board has not reported a value for every key nobody set: "Lowest latency" says the board
   * uses its own defaults, and until it tells them this is what the firmware is expected to do, not what it did.
   */
  assumed: boolean;
  /** The keys that were set and the board refused (`reply: "rejected"`), by name. */
  rejected: string[];
}

/** The profile the set keys make (see the top of this file), whether the board confirms it, and which keys it refused. */
export function profileOf(esp: Settings["esp"], config: BridgeState["config"] | undefined, linked: boolean): Profile {
  const set = setKeys(esp);
  const id: ProfileId = set.length === 0 ? "lowest" : set.length === 1 && esp.sniff === 1 ? "battery" : "custom";
  const known = (k: EspKey) => esp[k] !== undefined || (linked && reportedValue(config, k) !== null);
  return {
    id,
    assumed: id !== "custom" && !ESP_KEYS.every(known),
    rejected: set.filter((k) => linked && config?.find((c) => c.key === k)?.reply === "rejected").sort(byKeyOrder),
  };
}

/** The four plain keys first, in the order the group shows them, then any key the firmware added, by name: a sentence lists them the same way every time. */
const byKeyOrder = (a: string, b: string): number => {
  const rank = (k: string) => (isKey(k) ? ESP_KEYS.indexOf(k) : ESP_KEYS.length);
  return rank(a) - rank(b) || a.localeCompare(b);
};

export const profileLabel = (id: ProfileId): string => (id === "custom" ? "Custom" : PRESETS[id].label);

/** The profile's name for a line of text: "Lowest latency", or "Lowest latency (assumed)" while the board has not confirmed it. */
export const profileText = (p: Pick<Profile, "id" | "assumed">): string => `${profileLabel(p.id)}${p.assumed ? " (assumed)" : ""}`;

/**
 * The edits a preset makes, as (path in `Settings`, value): the keys it sets, and `undefined` (the key is removed, the board's own
 * default applies) for the other three. Lowest latency removes all four; Battery saver sets `sniff` to 1 and removes the rest.
 */
export function profileEdits(id: PresetId): [string, number | undefined][] {
  return ESP_KEYS.map((k) => [`esp.${k}`, PRESETS[id].set[k]]);
}

/**
 * The line at the right of the folded Connection group: the profile, and a warning instead of it when the board refused a key (the
 * person has to see that without opening the group). `names` turns a key into the words of a sentence.
 */
export function connectionSummary(profile: Profile, names: (key: string) => string): { text: string; warn: boolean } {
  if (profile.rejected.length > 0) return { text: `board rejected ${profile.rejected.map(names).join(", ")}`, warn: true };
  return { text: profileText(profile).toLowerCase(), warn: false };
}

export interface ConnectionStatus {
  tone: "ok" | "warn" | "";
  text: string;
}

/** The name of a key for a sentence: the plain label of the four, the schema's label of a key added later. */
const nameOf = (def: ConfigKeyDef): string => (isKey(def.name) ? ESP_LABELS[def.name] : def.label);

/**
 * The one status line under the connection controls: what the board did with the values that were set. Replaces the per-row pills
 * ("Set", "applied", "ESP32 reports ...") of the old ESP32 link card.
 */
export function connectionStatus(schema: readonly ConfigKeyDef[], esp: Settings["esp"], config: BridgeState["config"] | undefined, linked: boolean): ConnectionStatus {
  if (!linked) return { tone: "", text: "The board is not connected: changes are sent when it is." };
  const set = schema.filter((d) => esp[d.name] !== undefined);
  if (set.length === 0) return { tone: "", text: "The board uses its own defaults." };
  const reply = (d: ConfigKeyDef) => config?.find((c) => c.key === d.name)?.reply ?? null;
  const rejected = set.filter((d) => reply(d) === "rejected");
  if (rejected.length > 0) return { tone: "warn", text: `The board rejected ${rejected.map(nameOf).join(", ")}.` };
  const silent = set.filter((d) => reply(d) === "no-reply");
  if (silent.length > 0) return { tone: "warn", text: `The board did not answer for ${silent.map(nameOf).join(", ")}: older firmware?` };
  const waiting = set.filter((d) => reply(d) === null);
  if (waiting.length > 0) return { tone: "", text: "Sending to the board…" };
  return { tone: "ok", text: set.length === 1 ? "The board applied it." : set.length === 2 ? "The board applied both." : `The board applied all ${set.length}.` };
}
