import assert from "node:assert/strict";
import type { BridgeState, ConfigKeyDef } from "../api";
import {
  ESP_LABELS,
  FIRMWARE_DEFAULTS,
  PRESETS,
  connectionStatus,
  connectionSummary,
  effectiveValues,
  espName,
  optionLabel,
  profileEdits,
  profileLabel,
  profileOf,
  profileText,
  reportedValue,
  setKeys,
  SNIFF_ORDER,
  sniffChoices,
} from "./profile";

const def = (name: string, over: Partial<ConfigKeyDef> = {}): ConfigKeyDef => ({ id: 1, name, min: 0, max: 100, label: name, help: "", options: [], applies: "immediately", ...over });
const SCHEMA: ConfigKeyDef[] = [
  def("gap", { min: 1, max: 100, label: "Report gap" }),
  def("mode", { max: 1, label: "Send mode", options: [[0, "Fixed cadence"], [1, "On arrival"]] }),
  def("gyro", { max: 2, label: "Gyro scaling", options: [[0, "Off"], [1, "Above 15 ms"], [2, "Always"]] }),
  def("sniff", { max: 2, label: "Power saving", options: [[0, "Off (lowest latency)"], [1, "On (power saving)"], [2, "Auto"]] }),
];
type Config = BridgeState["config"];

// --- the firmware's defaults are only for showing a value in force; the profiles are made of which keys are set -----------------------------------
assert.deepEqual(FIRMWARE_DEFAULTS, { gap: 6, mode: 1, gyro: 2, sniff: 2 }, "PROCON_CFG_MIN_GAP_MS 6, SEND_MODE 1, GYRO_MODE 2, ALLOW_SNIFF 2 = auto (0 before firmware 0.5.1)");
assert.deepEqual(PRESETS.lowest.set, {}, "Lowest latency sets nothing: the board's own defaults");
assert.deepEqual(PRESETS.battery.set, { sniff: 1 }, "Battery saver sets only Bluetooth power saving");

// --- profileOf: nothing set is Lowest latency, only sniff 1 is Battery saver, any other key is Custom ---------------------------------------------------
const linked = true;
const confirmed: Config = [
  { key: "gap", desired: null, reported: 6, reply: null },
  { key: "mode", desired: null, reported: 1, reply: null },
  { key: "gyro", desired: null, reported: 2, reply: null },
  { key: "sniff", desired: null, reported: 0, reply: null },
];
assert.deepEqual(profileOf({}, confirmed, linked), { id: "lowest", assumed: false, rejected: [] }, "nothing set, the board reported its own values");
assert.equal(profileOf({ sniff: 1 }, confirmed, linked).id, "battery");
assert.equal(profileOf({ sniff: 0 }, confirmed, linked).id, "custom", "sniff set to 0 is a key that was set, not nothing");
assert.equal(profileOf({ gap: 6 }, confirmed, linked).id, "custom", "a key set to the board's default number is still set");
assert.equal(profileOf({ gap: 4 }, confirmed, linked).id, "custom", "another interval");
assert.equal(profileOf({ mode: 0 }, confirmed, linked).id, "custom", "another timing");
assert.equal(profileOf({ gyro: 1 }, confirmed, linked).id, "custom", "another gyro fix");
assert.equal(profileOf({ sniff: 1, gap: 4 }, confirmed, linked).id, "custom", "power saving on is not enough: the rest must be unset");
assert.equal(profileOf({ sniff: 1, mode: 1 }, confirmed, linked).id, "custom");
assert.equal(profileOf({ gap: 4, mode: 0, gyro: 0, sniff: 1 }, confirmed, linked).id, "custom", "nothing like either");
assert.equal(profileOf({ rssi_floor: 40 }, confirmed, linked).id, "custom", "a key the firmware added later counts as set too");
assert.deepEqual(["lowest", "battery", "custom"].map((p) => profileLabel(p as "lowest")), ["Lowest latency", "Battery saver", "Custom"]);

// no board link: the profile is assumed, not confirmed (nothing reported its own values)
assert.deepEqual(profileOf({}, undefined, false), { id: "lowest", assumed: true, rejected: [] }, "not linked: Lowest latency is only assumed");
assert.deepEqual(profileOf({}, [], false), { id: "lowest", assumed: true, rejected: [] }, "not linked, an empty report");
assert.deepEqual(profileOf({}, confirmed, false), { id: "lowest", assumed: true, rejected: [] }, "a report from an earlier link does not count while there is none now");
assert.deepEqual(profileOf({ sniff: 1 }, undefined, false), { id: "battery", assumed: true, rejected: [] }, "Battery saver is assumed too: the three unset keys are the board's");
assert.deepEqual(profileOf({}, confirmed.slice(0, 3), linked), { id: "lowest", assumed: true, rejected: [] }, "linked, but one unset key has no reported value: assumed");
assert.equal(profileOf({ sniff: 1 }, confirmed.slice(0, 3), linked).assumed, false, "the key that is set needs no report");
assert.equal(profileOf({ gap: 4 }, undefined, false).assumed, false, "Custom is what it is: a key was set, nothing is assumed about its name");
assert.equal(profileText(profileOf({}, undefined, false)), "Lowest latency (assumed)");
assert.equal(profileText(profileOf({}, confirmed, linked)), "Lowest latency");
assert.equal(profileText(profileOf({ gap: 4 }, undefined, false)), "Custom");

// a key the board refused
const refused: Config = [{ key: "gap", desired: 4, reported: null, reply: "rejected" }, ...confirmed.slice(1)];
assert.deepEqual(profileOf({ gap: 4 }, refused, linked), { id: "custom", assumed: false, rejected: ["gap"] }, "the refused key is named");
assert.deepEqual(profileOf({ gap: 4 }, refused, false).rejected, [], "without a link the reply is not current");
assert.deepEqual(profileOf({}, refused, linked).rejected, [], "a key that is not set was not refused by anything the app sent");
const bothRefused: Config = [{ key: "gap", desired: 4, reported: null, reply: "rejected" }, { key: "sniff", desired: 1, reported: null, reply: "rejected" }];
assert.deepEqual(profileOf({ sniff: 1, gap: 4 }, bothRefused, linked).rejected, ["gap", "sniff"], "every refused key, in the order the group shows the keys");
// and the folded group says so instead of the profile
const name = (k: string) => espName(k, SCHEMA);
assert.deepEqual(connectionSummary(profileOf({ gap: 4 }, refused, linked), name), { text: "board rejected Send interval", warn: true }, "a warning overrides the profile in the folded summary");
assert.deepEqual(connectionSummary(profileOf({}, confirmed, linked), name), { text: "lowest latency", warn: false });
assert.deepEqual(connectionSummary(profileOf({}, undefined, false), name), { text: "lowest latency (assumed)", warn: false });
assert.deepEqual(connectionSummary(profileOf({ gap: 4 }, undefined, false), name), { text: "custom", warn: false });
const both: Config = [{ key: "gap", desired: 4, reported: null, reply: "rejected" }, { key: "mode", desired: 0, reported: null, reply: "rejected" }];
assert.equal(connectionSummary(profileOf({ gap: 4, mode: 0 }, both, linked), name).text, "board rejected Send interval, Send timing");

// --- effectiveValues: what was set, else what the board reports, else the firmware default (for showing the value in force) --------------------------------------
assert.deepEqual(effectiveValues({}, undefined), FIRMWARE_DEFAULTS, "no bridge state yet: the defaults");
assert.deepEqual(effectiveValues({}, []), FIRMWARE_DEFAULTS);
const reported: Config = [
  { key: "gap", desired: null, reported: 8, reply: null },
  { key: "mode", desired: null, reported: 0, reply: null },
  { key: "gyro", desired: null, reported: null, reply: null },
  { key: "sniff", desired: null, reported: 1, reply: null },
];
assert.deepEqual(effectiveValues({}, reported), { gap: 8, mode: 0, gyro: 2, sniff: 1 }, "the board's own values count (a variant build), a key it does not report keeps the default");
assert.deepEqual(effectiveValues({ gap: 12, sniff: 0 }, reported), { gap: 12, mode: 0, gyro: 2, sniff: 0 }, "a value that was set wins over the report");
assert.equal(profileOf({}, reported, linked).id, "lowest", "a board with other defaults of its own is still 'nothing set': its own defaults apply");
assert.deepEqual(setKeys({ gap: 6, sniff: 0 }).sort(), ["gap", "sniff"]);
assert.equal(reportedValue(reported, "gap"), 8);
assert.equal(reportedValue(reported, "gyro"), null, "a key it does not report");
assert.equal(reportedValue(undefined, "gap"), null);

// --- power saving: Off / Auto / On, and the board's own default is Auto since firmware 0.5.1 --------------------------------------------------------------
{
  const board051: Config = [
    { key: "gap", desired: null, reported: 6, reply: null },
    { key: "mode", desired: null, reported: 1, reply: null },
    { key: "gyro", desired: null, reported: 2, reply: null },
    { key: "sniff", desired: null, reported: 2, reply: null },
  ];
  // nothing set is Lowest latency, and "Auto" is what the board does then (its report, or the firmware default before it has reported)
  assert.deepEqual(profileOf({}, board051, linked), { id: "lowest", assumed: false, rejected: [] }, "a 0.5.1 board that reports sniff 2: nothing set");
  assert.equal(effectiveValues({}, board051).sniff, 2, "unset: the board's own default, Auto");
  assert.equal(effectiveValues({}, undefined).sniff, 2, "before the board has reported: the firmware default, Auto");
  // a 0.5.0 board reports 0 for the same unset key: the profile derivation stays right, Off is what it does
  assert.deepEqual(profileOf({}, confirmed, linked), { id: "lowest", assumed: false, rejected: [] }, "a 0.5.0 board (sniff 0): still nothing set");
  assert.equal(effectiveValues({}, confirmed).sniff, 0, "an older board's own default wins over the app's idea of the default");
  // setting a value is a set key: Auto set explicitly is Custom (no preset), On alone is Battery saver
  assert.equal(profileOf({ sniff: 2 }, board051, linked).id, "custom", "Auto set explicitly is a key that was set");
  assert.equal(profileOf({ sniff: 1 }, board051, linked).id, "battery");
  assert.equal(profileOf({ sniff: 0 }, board051, linked).id, "custom", "Off set explicitly");
  assert.deepEqual(effectiveValues({ sniff: 2 }, confirmed), { gap: 6, mode: 1, gyro: 2, sniff: 2 }, "a value that was set wins over the report");
  // the three choices, in the order Off, Auto, On
  assert.deepEqual(
    sniffChoices(SCHEMA[3]),
    [{ value: "0", label: "Off" }, { value: "2", label: "Auto" }, { value: "1", label: "On" }],
    "the control is Off / Auto / On, not 0 / 1 / 2",
  );
  assert.deepEqual(
    sniffChoices(def("sniff", { max: 1, options: [[0, "Off"], [1, "On"]] })),
    [{ value: "0", label: "Off" }, { value: "1", label: "On" }],
    "a schema without Auto shows two choices",
  );
  assert.deepEqual(
    sniffChoices(def("sniff", { max: 3, options: [[0, "Off"], [1, "On"], [2, "Auto"], [3, "Eco"]] })).map((c) => c.value),
    ["0", "2", "1", "3"],
    "a value this app does not know comes last, with the schema's label",
  );
  assert.deepEqual(SNIFF_ORDER, [0, 2, 1]);
  // an older board rejects Auto: the state names the key, the folded group and the status line say so
  const oldBoardRefusesAuto: Config = [
    { key: "gap", desired: null, reported: 6, reply: null },
    { key: "mode", desired: null, reported: 1, reply: null },
    { key: "gyro", desired: null, reported: 2, reply: null },
    { key: "sniff", desired: 2, reported: 0, reply: "rejected" },
  ];
  assert.deepEqual(profileOf({ sniff: 2 }, oldBoardRefusesAuto, linked), { id: "custom", assumed: false, rejected: ["sniff"] }, "the board refused sniff 2");
  assert.deepEqual(connectionSummary(profileOf({ sniff: 2 }, oldBoardRefusesAuto, linked), name), { text: "board rejected Bluetooth power saving", warn: true });
  assert.deepEqual(connectionStatus(SCHEMA, { sniff: 2 }, oldBoardRefusesAuto, true), { tone: "warn", text: "The board rejected Bluetooth power saving." });
  assert.equal(effectiveValues({ sniff: 2 }, oldBoardRefusesAuto).sniff, 2, "what was set is shown; the status line says the board did not take it");
  assert.equal(optionLabel(SCHEMA[3], 0), "Off");
  assert.equal(optionLabel(SCHEMA[3], 2), "Auto");
}

// --- profileEdits: what picking a preset writes: the keys it sets, and a removal (undefined) for each of the others --------------------------------------------
assert.deepEqual(profileEdits("lowest"), [["esp.gap", undefined], ["esp.mode", undefined], ["esp.gyro", undefined], ["esp.sniff", undefined]], "Lowest latency removes all four");
assert.deepEqual(profileEdits("battery"), [["esp.gap", undefined], ["esp.mode", undefined], ["esp.gyro", undefined], ["esp.sniff", 1]], "Battery saver sets power saving and removes the rest");
{
  // applied the way the store does: a value sets the key, undefined removes it
  const apply = (id: "lowest" | "battery", esp: Record<string, number>) => {
    const out = { ...esp };
    for (const [path, v] of profileEdits(id)) {
      if (v === undefined) delete out[path.slice(4)];
      else out[path.slice(4)] = v;
    }
    return out;
  };
  assert.deepEqual(apply("lowest", { gap: 9, mode: 0, gyro: 0, sniff: 1 }), {}, "Lowest latency leaves nothing set");
  assert.deepEqual(apply("battery", { gap: 9, mode: 0, gyro: 0 }), { sniff: 1 }, "Battery saver leaves only power saving");
  assert.deepEqual(apply("lowest", { rssi_floor: 40 }), { rssi_floor: 40 }, "a key the profiles do not know is not touched");
  assert.equal(profileOf(apply("lowest", { gap: 9 }), confirmed, linked).id, "lowest", "what it writes reads back as the same profile");
  assert.equal(profileOf(apply("battery", { gap: 9 }), confirmed, linked).id, "battery");
}

// --- the plain names ------------------------------------------------------------------------------------------------------------------
assert.deepEqual(ESP_LABELS, { gap: "Send interval", mode: "Send timing", gyro: "Gyro speed fix", sniff: "Bluetooth power saving" });
assert.equal(optionLabel(SCHEMA[1], 0), "Steady rhythm");
assert.equal(optionLabel(SCHEMA[1], 1), "As input arrives");
assert.equal(optionLabel(SCHEMA[2], 1), "Only when slow");
assert.equal(optionLabel(SCHEMA[3], 1), "On");
assert.equal(optionLabel(SCHEMA[0], 6), "6", "a numeric key shows the number");
const later = def("rssi_floor", { options: [[0, "Low"], [1, "High"]] });
assert.equal(optionLabel(later, 1), "High", "a key the firmware added shows the schema's label");
assert.deepEqual([espName("gap"), espName("rssi_floor", [...SCHEMA, later]), espName("nope", SCHEMA)], ["Send interval", "rssi_floor", "nope"], "the plain name of the four, the schema's label of another, else the key");

// --- connectionStatus: one line for what the board did ---------------------------------------------------------------------------------
const cfg = (...rows: [string, number | null, Config[number]["reply"]][]): Config => rows.map(([key, desired, reply]) => ({ key, desired, reported: desired, reply }));
assert.deepEqual(connectionStatus(SCHEMA, {}, undefined, false), { tone: "", text: "The board is not connected: changes are sent when it is." });
assert.deepEqual(connectionStatus(SCHEMA, { gap: 6 }, undefined, false).tone, "", "not connected: nothing to report whatever was set");
assert.deepEqual(connectionStatus(SCHEMA, {}, cfg(), true), { tone: "", text: "The board uses its own defaults." });
const all = { gap: 6, mode: 1, gyro: 2, sniff: 0 };
assert.deepEqual(
  connectionStatus(SCHEMA, all, cfg(["gap", 6, "applied"], ["mode", 1, "applied"], ["gyro", 2, "applied"], ["sniff", 0, "applied"]), true),
  { tone: "ok", text: "The board applied all 4." },
  "the profile case: all four applied",
);
assert.equal(connectionStatus(SCHEMA, { gap: 6 }, cfg(["gap", 6, "applied"]), true).text, "The board applied it.");
assert.equal(connectionStatus(SCHEMA, { gap: 6, mode: 1 }, cfg(["gap", 6, "applied"], ["mode", 1, "applied"]), true).text, "The board applied both.");
const mixed = connectionStatus(SCHEMA, all, cfg(["gap", 6, "applied"], ["mode", 1, "no-reply"], ["gyro", 2, "applied"], ["sniff", 0, "applied"]), true);
assert.deepEqual(mixed, { tone: "warn", text: "The board did not answer for Send timing: older firmware?" }, "the plain name, not the schema's");
const rejected = connectionStatus(SCHEMA, all, cfg(["gap", 6, "rejected"], ["mode", 1, "no-reply"], ["gyro", 2, "applied"], ["sniff", 0, "applied"]), true);
assert.deepEqual(rejected, { tone: "warn", text: "The board rejected Send interval." }, "a rejection is said first");
assert.equal(connectionStatus(SCHEMA, all, cfg(["gap", 6, null], ["mode", 1, "applied"]), true).text, "Sending to the board…", "a key not answered yet");
assert.equal(
  connectionStatus([...SCHEMA, later], { rssi_floor: 1 }, cfg(["rssi_floor", 1, "rejected"]), true).text,
  "The board rejected rssi_floor.",
  "a key the firmware added is named by its schema label",
);
console.log("profile ok");
