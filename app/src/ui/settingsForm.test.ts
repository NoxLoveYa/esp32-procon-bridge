import assert from "node:assert/strict";
import type { BridgeState, ConfigKeyDef } from "../api";
import { DEADZONE_STEP, DEADZONE_TOP, appliesText, currentText, espRows, parseNumberText, parseVidPid, rangeText, replyText, validateSetting, valueLabel } from "./settingsForm";

// The shape `get_config_schema` returns (the Rust ConfigKeyDef: options as [value, label] pairs, applies as a kebab-case word).
const def = (over: Partial<ConfigKeyDef> & Pick<ConfigKeyDef, "id" | "name" | "min" | "max">): ConfigKeyDef => ({
  label: over.name,
  help: "",
  options: [],
  applies: "immediately",
  ...over,
});
const SCHEMA: ConfigKeyDef[] = [
  def({ id: 1, name: "gap", min: 1, max: 100, label: "Report gap" }),
  def({ id: 2, name: "mode", min: 0, max: 1, label: "Send mode", options: [[0, "Fixed cadence"], [1, "On arrival"]] }),
  def({ id: 3, name: "gyro", min: 0, max: 2, label: "Gyro scaling", options: [[0, "Off"], [1, "Above 15 ms"], [2, "Always"]] }),
  def({ id: 4, name: "sniff", min: 0, max: 1, label: "Power saving", options: [[0, "Off (lowest latency)"], [1, "Allowed (power saving)"]], applies: "next-connection" }),
];

const ok = (path: string, value: unknown, schema = SCHEMA) => assert.equal(validateSetting(path, value, schema), null, `${path} = ${String(value)} is accepted`);
const bad = (path: string, value: unknown, schema = SCHEMA) => {
  const why = validateSetting(path, value, schema);
  assert.equal(typeof why, "string", `${path} = ${String(value)} is rejected`);
  assert.ok(why!.length > 0 && why!.endsWith("."), "with a sentence");
};

// --- deadzone: 0 <= d < 0.9 ----------------------------------------------------------------------------------------------------
ok("mapping.deadzone", 0);
ok("mapping.deadzone", 0.01);
ok("mapping.deadzone", 0.89);
ok("mapping.deadzone", 0.8999);
ok("mapping.deadzone", DEADZONE_TOP);
assert.ok(DEADZONE_TOP + DEADZONE_STEP > 0.9 - 1e-9, "the slider's top is the last step below the limit");
bad("mapping.deadzone", 0.9);
bad("mapping.deadzone", 0.91);
bad("mapping.deadzone", 1);
bad("mapping.deadzone", -0.01);
bad("mapping.deadzone", Number.NaN);
bad("mapping.deadzone", Infinity);
bad("mapping.deadzone", "0.1");
bad("mapping.deadzone", null);
bad("mapping.deadzone", undefined);

// --- trigger threshold: whole 0..255 ------------------------------------------------------------------------------------------
ok("mapping.trigger_threshold", 0);
ok("mapping.trigger_threshold", 30);
ok("mapping.trigger_threshold", 255);
bad("mapping.trigger_threshold", 256);
bad("mapping.trigger_threshold", -1);
bad("mapping.trigger_threshold", 30.5);
bad("mapping.trigger_threshold", Number.NaN);
bad("mapping.trigger_threshold", "30");

// --- layout, rumble, devices --------------------------------------------------------------------------------------------------
ok("mapping.layout", "positional");
ok("mapping.layout", "label");
bad("mapping.layout", "Label");
bad("mapping.layout", "");
ok("mapping.rumble", true);
ok("mapping.rumble", false);
bad("mapping.rumble", 1);
ok("devices.port", null);
ok("devices.port", "COM5");
bad("devices.port", 5);
ok("devices.pad", null);
ok("devices.format", null);
ok("devices.format", "dualsense");
ok("devices.format", "ds4");
bad("devices.format", "switch");
ok("devices.vidpid", null);
ok("devices.vidpid", [0x054c, 0x0ce6]);
ok("devices.vidpid", [0, 0xffff]);
bad("devices.vidpid", [0x10000, 1]);
bad("devices.vidpid", [-1, 1]);
bad("devices.vidpid", [1]);
bad("devices.vidpid", "054C:0CE6");

// --- every ESP32 key of the schema: both edges of its range, one step outside, a fraction ---------------------------------------
for (const k of SCHEMA) {
  const path = `esp.${k.name}`;
  ok(path, k.min);
  ok(path, k.max);
  bad(path, k.min - 1);
  bad(path, k.max + 1);
  bad(path, k.min + 0.5);
  bad(path, Number.NaN);
  bad(path, "1");
  bad(path, null);
  ok(path, undefined); // back to the firmware default
}
ok("esp.gap", 1);
ok("esp.gap", 100);
bad("esp.gap", 0);
bad("esp.gap", 101);
bad("esp.nope", 1);
bad("esp.nope", undefined);
bad("esp.gap", 5, []); // a schema that is not loaded yet knows no key
assert.match(validateSetting("esp.gap", 101, SCHEMA)!, /Report gap/, "the sentence names the setting by its label");
assert.match(validateSetting("esp.gap", 101, SCHEMA)!, /1 to 100/, "and its range");
assert.match(validateSetting("esp.mode", 5, SCHEMA)!, /Fixed cadence/, "an option key names its options");

// an option key whose values are not a contiguous range: only the options are valid
const GAPPY = [def({ id: 9, name: "profile", min: 0, max: 3, label: "Profile", options: [[0, "A"], [1, "B"], [3, "D"]] })];
ok("esp.profile", 3, GAPPY);
bad("esp.profile", 2, GAPPY);

// --- the table is data: a key the firmware adds later needs no code ----------------------------------------------------------
const NEXT = [...SCHEMA, def({ id: 5, name: "rssi_floor", min: 10, max: 90, label: "Signal floor", applies: "immediately-if-possible" })];
ok("esp.rssi_floor", 10, NEXT);
ok("esp.rssi_floor", 90, NEXT);
bad("esp.rssi_floor", 9, NEXT);
bad("esp.rssi_floor", 91, NEXT);
bad("esp.rssi_floor", 10, SCHEMA); // before the schema has it, it is not a setting
const rows = espRows(NEXT, { esp: { rssi_floor: 40 } }, []);
assert.equal(rows.length, 5, "one row per key of the schema");
assert.equal(rows[4].def.name, "rssi_floor");
assert.equal(rows[4].set, 40);

// --- number text ------------------------------------------------------------------------------------------------------------
assert.deepEqual(parseNumberText("42", true), { ok: true, value: 42 });
assert.deepEqual(parseNumberText(" 42 ", true), { ok: true, value: 42 }, "spaces around are ignored");
assert.deepEqual(parseNumberText("-3", true), { ok: true, value: -3 }, "a sign parses (the range check rejects it)");
assert.deepEqual(parseNumberText("0", true), { ok: true, value: 0 });
assert.equal(parseNumberText("1.5", true).ok, false, "a fraction is not a whole number");
assert.equal(parseNumberText("1e3", true).ok, false, "nor is an exponent");
assert.equal(parseNumberText("0x10", true).ok, false);
assert.equal(parseNumberText("", true).ok, false);
assert.equal(parseNumberText("   ", true).ok, false);
assert.equal(parseNumberText("abc", true).ok, false);
assert.equal(parseNumberText("12abc", true).ok, false);
assert.deepEqual(parseNumberText("0.25"), { ok: true, value: 0.25 });
assert.deepEqual(parseNumberText("0,25"), { ok: true, value: 0.25 }, "a comma is a decimal point");
assert.deepEqual(parseNumberText(".5"), { ok: true, value: 0.5 });
assert.deepEqual(parseNumberText("3."), { ok: true, value: 3 });
assert.deepEqual(parseNumberText("-0.5"), { ok: true, value: -0.5 });
assert.equal(parseNumberText("1.2.3").ok, false);
assert.equal(parseNumberText("NaN").ok, false);
assert.equal(parseNumberText("Infinity").ok, false);
assert.equal(parseNumberText(".").ok, false);
assert.equal(parseNumberText("1e2").ok, false);
const empty = parseNumberText("", true);
assert.ok(!empty.ok && empty.error === "Enter a number.");
const frac = parseNumberText("2.5", true);
assert.ok(!frac.ok && frac.error === "Enter a whole number.");

// parse then validate: what the number field does with each keystroke
const typed = (text: string, path: string, integer: boolean) => {
  const p = parseNumberText(text, integer);
  return p.ok ? validateSetting(path, p.value, SCHEMA) : p.error;
};
assert.equal(typed("256", "mapping.trigger_threshold", true), "The trigger threshold must be a whole number from 0 to 255.", "threshold 256 is rejected");
assert.equal(typed("255", "mapping.trigger_threshold", true), null);
assert.match(typed("0.9", "mapping.deadzone", false)!, /below 0.9/, "deadzone 0.9 is rejected");
assert.equal(typed("0,89", "mapping.deadzone", false), null);
assert.equal(typed("", "esp.gap", true), "Enter a number.");
assert.equal(typed("100", "esp.gap", true), null);
assert.match(typed("101", "esp.gap", true)!, /1 to 100/);

// --- VID:PID ----------------------------------------------------------------------------------------------------------------
assert.deepEqual(parseVidPid("054C:0CE6"), { ok: true, value: [0x054c, 0x0ce6] });
assert.deepEqual(parseVidPid("054c:0ce6"), { ok: true, value: [0x054c, 0x0ce6] });
assert.deepEqual(parseVidPid("0x1b1c:0x3a29"), { ok: true, value: [0x1b1c, 0x3a29] });
assert.deepEqual(parseVidPid("1b1c 3a29"), { ok: true, value: [0x1b1c, 0x3a29] });
assert.deepEqual(parseVidPid("  "), { ok: true, value: null }, "empty: no override");
assert.deepEqual(parseVidPid("ffff:ffff"), { ok: true, value: [0xffff, 0xffff] });
assert.equal(parseVidPid("054C").ok, false);
assert.equal(parseVidPid("054C:").ok, false);
assert.equal(parseVidPid("12345:0001").ok, false, "five digits are too many");
assert.equal(parseVidPid("zz:01").ok, false);
for (const [text, value] of [["054C:0CE6", [0x054c, 0x0ce6]], ["1:2", [1, 2]]] as const) {
  const p = parseVidPid(text);
  assert.ok(p.ok && validateSetting("devices.vidpid", p.value, SCHEMA) === null && JSON.stringify(p.value) === JSON.stringify(value));
}

// --- rows, labels, texts ----------------------------------------------------------------------------------------------------
const config: BridgeState["config"] = [
  { key: "gap", desired: 12, reported: 12, reply: "applied" },
  { key: "mode", desired: null, reported: 0, reply: null },
  { key: "gyro", desired: 2, reported: 1, reply: "rejected" },
  { key: "sniff", desired: null, reported: null, reply: null },
];
const r = espRows(SCHEMA, { esp: { gap: 12, gyro: 2 } }, config);
assert.deepEqual(r.map((x) => x.def.name), ["gap", "mode", "gyro", "sniff"], "the schema's order");
assert.deepEqual(r.map((x) => x.set), [12, null, 2, null], "unset keys are null: the firmware default");
assert.deepEqual(r.map((x) => x.reported), [12, 0, 1, null]);
assert.deepEqual(r.map((x) => x.reply), ["applied", null, "rejected", null], "a reply only counts for a key the user set");
assert.deepEqual(espRows(SCHEMA, { esp: {} }, undefined).map((x) => [x.set, x.reported, x.reply]), [[null, null, null], [null, null, null], [null, null, null], [null, null, null]], "no bridge state yet");

assert.equal(valueLabel(SCHEMA[1], 1), "On arrival");
assert.equal(valueLabel(SCHEMA[0], 12), "12", "a numeric key shows the number");
assert.equal(valueLabel(SCHEMA[1], 7), "7", "an unknown option shows the number");
assert.equal(currentText(r[0]), "Set to 12");
assert.equal(currentText(r[1]), "Firmware default: Fixed cadence", "unset: the default, with the value the ESP32 reports");
assert.equal(currentText(r[3]), "Firmware default", "unset and not connected");
assert.equal(currentText(r[2]), "Set to Always");
assert.equal(replyText("applied"), "applied");
assert.equal(replyText("rejected"), "rejected by the ESP32");
assert.match(replyText("no-reply"), /no reply/);
assert.equal(replyText(null), "not sent yet");
assert.match(appliesText("immediately"), /at once/);
assert.match(appliesText("next-connection"), /next time/);
assert.match(appliesText("immediately-if-possible"), /at once when/);
assert.equal(rangeText(SCHEMA[0]), "a whole number from 1 to 100");
assert.equal(rangeText(SCHEMA[2]), "one of Off, Above 15 ms, Always");
console.log("settingsForm ok");
