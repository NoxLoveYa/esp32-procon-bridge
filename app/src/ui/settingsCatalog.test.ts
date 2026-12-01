import assert from "node:assert/strict";
import type { ConfigKeyDef } from "../api";
import {
  CURVE_NAMES,
  GROUPS,
  SETTINGS,
  TOUCH_DOES_LABELS,
  buildCatalog,
  filterCatalog,
  groupDef,
  isGroupOpen,
  matchesQuery,
  thresholdToPercent,
  touchDoes,
  touchDoesEdits,
  type FilterContext,
  type SettingDef,
} from "./settingsCatalog";
import { THRESHOLD_MAX, THRESHOLD_MIN, validateSetting } from "./settingsForm";
import { defaultTouchpad } from "./touchForm";

const catalog = buildCatalog([]);
const ctx = (over: Partial<FilterContext> = {}): FilterContext => ({ query: "", showAdvanced: false, joystick: true, strength: true, ...over });
const ids = (over: Partial<FilterContext> = {}, c: readonly SettingDef[] = catalog) => [...filterCatalog(c, ctx(over)).ids];
const find = (query: string, over: Partial<FilterContext> = {}) => ids({ query, showAdvanced: true, ...over });

// --- the catalog itself -------------------------------------------------------------------------------------------------------------
assert.deepEqual(GROUPS.map((g) => g.id), ["controls", "touchpad", "finetune", "switch", "connection", "hardware", "app"], "the groups, in the order of the drawer");
assert.deepEqual(GROUPS.filter((g) => g.advanced).map((g) => g.id), ["finetune", "connection", "hardware"], "three groups are Advanced");
assert.deepEqual(GROUPS.filter((g) => g.open).map((g) => g.id), ["controls", "touchpad"], "Controls and Touchpad start open");
assert.equal(new Set(SETTINGS.map((d) => d.id)).size, SETTINGS.length, "ids are unique");
assert.ok(SETTINGS.every((d) => d.label && d.help && GROUPS.some((g) => g.id === d.group)), "every setting has a label, a help line and a group");
assert.ok(SETTINGS.every((d) => d.help.length <= 120), "the help is one short line");

// --- every setting of the old UI is still reachable (the settings map) ------------------------------------------------------------------------
for (const old of [
  "layout", "deadzone", "trigger", "rumble", // Mapping
  "tp-does", "tp-response", "tp-sensitivity", "tp-strength", "tp-deadzone", "tp-max", "tp-smoothing", "tp-glide", "tp-mix", "tp-invert", "tp-press", // Touchpad
  "gap", "mode", "gyro", "sniff", "reset-board", // ESP32 link
  "port", "pad", "vidpid", "format", "board", // Devices and Firmware's board
  "startup", "autobridge", "tray", "measure", // the title bar's popover
  "pairing", // the Switch card
]) assert.ok(SETTINGS.some((d) => d.id === old), `${old} has a place in the drawer`);

// --- the search: label, help text and the old names --------------------------------------------------------------------------------------
assert.deepEqual(find(""), ids({ showAdvanced: true }), "an empty search shows everything");
assert.deepEqual(find("   "), ids({ showAdvanced: true }), "spaces too");
assert.ok(find("dead zone").includes("deadzone"), "a label");
assert.ok(find("DEAD ZONE").includes("deadzone"), "any case");
assert.ok(find("deadzone").includes("deadzone") && find("deadzone").includes("tp-deadzone"), "the old one-word name finds both dead zones");
assert.ok(find("gap").includes("gap"), "the old name 'gap' finds Send interval");
assert.ok(find("report gap").includes("gap"), "and 'report gap'");
assert.ok(find("sniff").includes("sniff"), "'sniff' finds Bluetooth power saving");
assert.ok(find("gyro scaling").includes("gyro"), "'gyro scaling' finds Gyro speed fix");
assert.ok(find("send mode").includes("mode"), "'send mode' finds Send timing");
assert.ok(find("rumble").includes("rumble"), "'rumble' finds Vibration");
assert.ok(find("threshold").includes("trigger"), "'threshold' finds the trigger press point");
assert.ok(find("release").includes("tp-glide"), "'release' finds Glide after lift");
assert.ok(find("max deflection").includes("tp-max"), "'max deflection' finds Max stick push");
assert.ok(find("combine").includes("tp-mix"), "'combine' finds Mix with the real stick");
assert.ok(find("invert y").includes("tp-invert"), "'invert y' finds Invert up/down");
assert.ok(find("report layout").includes("format"), "'report layout' finds Report format");
assert.ok(find("com").includes("port"), "a part of a word counts");
assert.ok(find("trigger").includes("trigger") && !find("trigger").includes("layout"), "other settings stay out");
assert.ok(find("resting finger").includes("tp-deadzone"), "words of the help text count");
assert.ok(find("cross").includes("layout"), "the help text of Face buttons");
assert.deepEqual(find("zzzz"), [], "no match, no rows");
assert.ok(find("tray").includes("tray"), "a word from the label");
assert.ok(find("pair").includes("pairing"), "'pair' finds Pair a new Switch");
assert.ok(find("trigger press").includes("trigger") && find("press trigger").includes("trigger"), "every word must match, in any order");
assert.deepEqual(find("trigger zzzz"), [], "a word that matches nothing leaves nothing");
assert.equal(matchesQuery(SETTINGS[0], "face buttons"), true);
assert.equal(matchesQuery(SETTINGS[0], "gyro"), false);

// --- Show advanced -------------------------------------------------------------------------------------------------------------------------
const basic = filterCatalog(catalog, ctx());
assert.deepEqual(basic.groups, ["controls", "touchpad", "switch", "app"], "Show advanced off: the three Advanced groups are gone");
assert.ok(![...basic.ids].some((id) => ["gap", "mode", "gyro", "sniff", "profile", "port", "pad", "vidpid", "format", "board", "tp-deadzone"].includes(id)), "and none of their rows");
assert.ok(!basic.ids.has("measure"), "the Advanced row of App is hidden too");
assert.ok(basic.ids.has("tray") && basic.ids.has("startup") && basic.ids.has("autobridge"), "while its basic rows stay");
const advanced = filterCatalog(catalog, ctx({ showAdvanced: true }));
assert.deepEqual(advanced.groups, GROUPS.map((g) => g.id), "Show advanced on: all seven groups");
assert.ok(advanced.ids.has("measure") && advanced.ids.has("gap") && advanced.ids.has("board"));
assert.equal(basic.hiddenAdvanced, 0, "not searching: nothing is counted as hidden");
const hiddenHit = filterCatalog(catalog, ctx({ query: "sniff" }));
assert.deepEqual([hiddenHit.ids.size, hiddenHit.hiddenAdvanced, hiddenHit.groups], [0, 1, []], "a search that only matches Advanced rows says so, and shows none");
assert.equal(filterCatalog(catalog, ctx({ query: "deadzone" })).hiddenAdvanced, 1, "'deadzone' finds a basic one and hides the touchpad's Advanced one");
assert.ok(filterCatalog(catalog, ctx({ query: "deadzone" })).ids.has("deadzone"));

// --- rows that mean something only under a condition ---------------------------------------------------------------------------------------------
const capture = filterCatalog(catalog, ctx({ joystick: false, showAdvanced: true }));
assert.deepEqual(capture.groups, ["controls", "touchpad", "switch", "connection", "hardware", "app"], "Capture button: the fine-tune group has no row, so it is not shown");
assert.deepEqual([...capture.ids].filter((id) => id.startsWith("tp-")), ["tp-does"], "and the Touchpad group is one row (not the 11 of the old Joystick mode)");
const noStrength = filterCatalog(catalog, ctx({ strength: false, showAdvanced: true }));
assert.ok(!noStrength.ids.has("tp-strength") && noStrength.ids.has("tp-deadzone"), "Straight or Custom curve: no curve strength");
assert.ok(find("curve", { joystick: false }).every((id) => !id.startsWith("tp-") || id === "tp-does"), "a search does not show touchpad rows that mean nothing now");

// --- a key the firmware adds later is one more row in Connection ------------------------------------------------------------------------------------
const later: ConfigKeyDef = { id: 5, name: "rssi_floor", min: 10, max: 90, label: "Signal floor", help: "Lowest signal strength to accept.", options: [], applies: "immediately" };
const grown = buildCatalog([later, { ...later, id: 1, name: "gap", label: "Report gap" }]);
assert.equal(grown.length, SETTINGS.length + 1, "gap is known: only the new key is added");
const extra = grown.find((d) => d.id === "esp:rssi_floor")!;
assert.deepEqual([extra.group, extra.label, extra.help], ["connection", "Signal floor", "Lowest signal strength to accept."]);
assert.ok(ids({ query: "signal", showAdvanced: true }, grown).includes("esp:rssi_floor"), "and it can be searched");
assert.ok(!ids({ query: "signal" }, grown).includes("esp:rssi_floor"), "and it is Advanced like its group");

// --- the groups remember what was opened or closed ---------------------------------------------------------------------------------------------------
assert.equal(isGroupOpen({}, "controls"), true, "a group never touched is as GROUPS says");
assert.equal(isGroupOpen({}, "hardware"), false);
assert.equal(isGroupOpen({ controls: false }, "controls"), false, "closed by the person");
assert.equal(isGroupOpen({ hardware: true }, "hardware"), true, "opened by the person");
assert.equal(groupDef("connection").title, "Connection");

// --- the trigger press point in % ------------------------------------------------------------------------------------------------------------------------
// The slider runs over the stored byte (min 1, max 255, step 1, value = the byte) and only its text is a percentage, so no byte can drift.
assert.equal(thresholdToPercent(30), 12, "the default 30 is 12 %");
assert.equal(thresholdToPercent(0), 0);
assert.equal(thresholdToPercent(255), 100);
assert.equal(thresholdToPercent(128), 50);
assert.equal(thresholdToPercent(1), 1, "a byte that is not 0 never reads 0 %, the value that is refused");
{
  let last = 0;
  for (let t = THRESHOLD_MIN; t <= THRESHOLD_MAX; t++) {
    // what the range input does with its value: a string in, `Number(...)` out, then the edit the store checks
    const edited = Number(String(t));
    assert.equal(edited, t, `byte ${t} comes back as byte ${t} (no drift)`);
    assert.equal(validateSetting("mapping.trigger_threshold", edited, []), null, `byte ${t} is a value Rust accepts`);
    const p = thresholdToPercent(t);
    assert.ok(p >= 1 && p <= 100 && p >= last, `byte ${t} reads as ${p} %, never going back`);
    last = p;
  }
}
assert.notEqual(validateSetting("mapping.trigger_threshold", 0, []), null, "0 is refused: it would hold ZL / ZR with the trigger at rest");
assert.ok(30 >= THRESHOLD_MIN && 30 <= THRESHOLD_MAX, "the default 30 is on the slider");

// --- "Touchpad does": one control for two settings ---------------------------------------------------------------------------------------------------
const tp = defaultTouchpad();
assert.equal(touchDoes(tp), "capture", "the default: Capture button");
assert.equal(touchDoes({ mode: "joystick", stick: "left" }), "left");
assert.equal(touchDoes({ mode: "joystick", stick: "right" }), "right");
assert.equal(touchDoes({ mode: "default", stick: "left" }), "capture", "in Capture mode the stick does not matter");
assert.deepEqual(touchDoesEdits("capture"), [["mapping.touchpad.mode", "default"]], "Capture button: only the mode");
assert.deepEqual(touchDoesEdits("left"), [["mapping.touchpad.mode", "joystick"], ["mapping.touchpad.stick", "left"]]);
assert.deepEqual(touchDoesEdits("right"), [["mapping.touchpad.mode", "joystick"], ["mapping.touchpad.stick", "right"]]);
for (const v of ["capture", "left", "right"] as const) {
  for (const [path, value] of touchDoesEdits(v)) assert.equal(validateSetting(path, value, []), null, `${path} = ${value} passes the same check Rust makes`);
}
assert.deepEqual(TOUCH_DOES_LABELS, { capture: "Capture button", left: "Moves left stick", right: "Moves right stick" });
assert.deepEqual(CURVE_NAMES, { linear: "Straight", power: "Gentle start", s_curve: "S-curve", custom: "Custom" });
console.log("settingsCatalog ok");
