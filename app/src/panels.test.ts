/**
 * What the panels stand on, without a browser: the settings edits with the form's own validator (`ui/settingsForm.ts`
 * installed the way `SettingsDrawer` installs it), the values of the board's keys in force and the status line of the Connection group, the flash job as the
 * Firmware panel reads it (bytes over the whole job, the erase effect), and the fake backend's warm start and mid-flash
 * replay that the Latency, Log and Firmware screens are reviewed with.
 */
import assert from "node:assert/strict";

const mem = new Map<string, string>();
(globalThis as unknown as { localStorage: Storage }).localStorage = {
  getItem: (k: string) => mem.get(k) ?? null,
  setItem: (k: string, v: string) => void mem.set(k, v),
  removeItem: (k: string) => void mem.delete(k),
  clear: () => mem.clear(),
  key: () => null,
  length: 0,
};

const { useTransport, api } = await import("./api");
type FlashProgress = import("./api").FlashProgress;
const { MockBackend, transportOf } = await import("./mock");
const store = await import("./store");
const { useStore, useLive, useLatency, useLog, teardown } = store;
const { validateSetting } = await import("./ui/settingsForm");
const { effectiveValues, connectionStatus, profileOf } = await import("./ui/profile");
const { buildCatalog } = await import("./ui/settingsCatalog");
const { flashView } = await import("./ui/flash");
const { seriesOf } = await import("./ui/graph");

const state = () => useStore.getState();
const tick = (ms = 0) => new Promise<void>((r) => setTimeout(r, ms));

async function boot(scenario: Parameters<typeof MockBackend.prototype.scenario>[0] = "streaming", extra: ConstructorParameters<typeof MockBackend>[0] = {}) {
  teardown();
  useLive.setState({ live: null });
  useLatency.setState({ seconds: [] });
  useLog.setState({ lines: [] });
  useStore.setState({ bridge: null, settings: null, schema: [], draft: {}, flash: null, notice: null, error: null, pairAsk: false, drawerTarget: null });
  const mock = new MockBackend({ drive: false, scenario, ...extra });
  useTransport(transportOf(mock));
  await state().init();
  return mock;
}

// --- the form's validator, which is the store's own --------------------------------------------------------------------------
let mock = await boot();
const sent: Record<string, unknown>[] = [];
const realInvoke = mock.invoke.bind(mock);
mock.invoke = (cmd: string, args?: Record<string, unknown>) => {
  if (cmd === "set_settings") sent.push(args ?? {});
  return realInvoke(cmd, args);
};

assert.match(state().editSetting("esp.gap", 101) ?? "", /Report gap.*1 to 100/, "a value above the schema range is refused before it is sent");
assert.match(state().editSetting("esp.mode", 5) ?? "", /Fixed cadence/, "an option key names its options");
assert.ok(state().editSetting("mapping.deadzone", 0.9), "deadzone 0.9 is refused");
assert.ok(state().editSetting("mapping.trigger_threshold", 256), "threshold 256 is refused");
assert.match(state().editSetting("mapping.trigger_threshold", 0) ?? "", /from 1 to 255/, "threshold 0 is refused: it would hold ZL / ZR at rest");
assert.ok(state().editSetting("devices.vidpid", [0x10000, 1]), "a USB id above 16 bits is refused");
await tick(store.SETTINGS_DEBOUNCE_MS + 60);
assert.equal(sent.length, 0, "nothing was sent for any of them");
assert.deepEqual(state().draft, {}, "and nothing is waiting");

assert.equal(state().editSetting("esp.gap", 100), null);
assert.equal(state().editSetting("esp.gap", 12), null, "a good value is accepted");
state().editSetting("devices.vidpid", [0x054c, 0x0ce6]);
state().editSetting("devices.format", "ds4");
await tick(store.SETTINGS_DEBOUNCE_MS + 60);
assert.equal(sent.length, 1, "edits of different panels in one debounce are one set_settings");
assert.equal(mock.settings.esp.gap, 12);
assert.deepEqual(mock.settings.devices.vidpid, [0x054c, 0x0ce6]);
assert.equal(mock.settings.devices.format, "ds4");

state().editSetting("devices.vidpid", null);
state().editSetting("devices.format", null);
await tick(store.SETTINGS_DEBOUNCE_MS + 60);
assert.equal(mock.settings.devices.vidpid, null, "clearing the override sends null: automatic");
assert.equal(mock.settings.devices.format, null);

// the values in force: what was set wins, the rest is what the ESP32 reports (its firmware defaults), and the status line says what it did
{
  const { config } = state().bridge!;
  const eff = effectiveValues(state().settings!.esp, config);
  assert.deepEqual(eff, { gap: 12, mode: 1, gyro: 2, sniff: 2 }, "a set key: its value; an unset key: the firmware default the ESP32 reports (power saving auto)");
  assert.equal(profileOf(state().settings!.esp, config, true).id, "custom", "gap 12 is neither profile");
  assert.deepEqual(connectionStatus(state().schema, state().settings!.esp, config, true), { tone: "ok", text: "The board applied it." }, "the one key that was set was applied");
}

// back to the firmware default: the key leaves the settings that are sent
state().resetEspKey("gap");
await tick(store.SETTINGS_DEBOUNCE_MS + 60);
assert.equal("gap" in mock.settings.esp, false, "a reset key is unset, not set to the default's number");
assert.equal(effectiveValues(state().settings!.esp, state().bridge!.config).gap, 6, "and the firmware default (6 ms) is in force again");

// the whole reset
state().editSetting("esp.gyro", 2);
state().editSetting("esp.sniff", 1);
await state().commitSettings();
assert.deepEqual(Object.keys(mock.settings.esp).sort(), ["gyro", "sniff"]);
await state().resetEsp();
assert.deepEqual(mock.settings.esp, {}, "reset_esp_config clears every key");
assert.deepEqual(state().settings!.esp, {}, "and the page copy follows");

// a key the firmware adds later: the page renders it from the schema, no code involved
{
  const next = [...state().schema, { id: 5, name: "rssi_floor", min: 10, max: 90, label: "Signal floor", help: "", options: [] as [number, string][], applies: "immediately" as const }];
  assert.equal(validateSetting("esp.rssi_floor", 40, next), null);
  assert.equal(validateSetting("esp.rssi_floor", 91, next) === null, false);
  const extra = buildCatalog(next).filter((d) => d.id === "esp:rssi_floor");
  assert.deepEqual(extra.map((d) => [d.group, d.label]), [["connection", "Signal floor"]], "and the drawer's Connection group gets its row");
}

// --- the flash job as the Firmware panel reads it ----------------------------------------------------------------------------
mock = await boot();
mock.settings.esp = { gap: 20 };
mock.world.paired = true;
{
  const events: FlashProgress[] = [];
  const off = await api.onFlashProgress((p) => events.push(p));
  const job = state().flashBundled(false);
  await tick();
  mock.advance(60_000);
  await job;
  off();
  const writing = events.filter((e) => e.stage === "writing");
  assert.ok(writing.length > 5, "several writing events");
  assert.equal(new Set(events.filter((e) => e.total > 0).map((e) => e.total)).size, 1, "one total for the whole job");
  const dones = events.map((e) => e.done);
  assert.deepEqual(dones, [...dones].sort((a, b) => a - b), "done only grows");
  const last = events[events.length - 1];
  assert.deepEqual([last.stage, last.done === last.total], ["done", true], "the job ends at its total");
  assert.equal(writing[writing.length - 1].done, writing[0].total, "the last write reaches the total");
  assert.equal(flashView(events[0], false).pct, null, "connecting has no total yet");
  const mid = writing[Math.floor(writing.length / 2)];
  const pct = flashView(mid, false).pct!;
  assert.ok(pct > 0 && pct < 100, `a write in the middle is partway (${pct} %)`);
  assert.equal(mock.world.paired, true, "a normal flash keeps the pairing");
  assert.deepEqual(mock.settings.esp, { gap: 20 }, "and the ESP32 settings");
}
{
  const stages: string[] = [];
  const off = await api.onFlashProgress((p) => stages.push(p.stage));
  const job = state().flashBundled(true);
  await tick();
  mock.advance(60_000);
  await job;
  off();
  assert.ok(stages.includes("erasing") && stages.indexOf("erasing") < stages.indexOf("writing"), "the erase comes before the writes");
  assert.equal(mock.world.paired, false, "an erase forgets the Switch");
  assert.deepEqual(mock.settings.esp, {}, "and puts the ESP32 settings back to the firmware defaults");
}
{
  // a failed flash changes nothing on the board
  mock.world.paired = true;
  mock.settings.esp = { gap: 20 };
  mock.world.flashFails = true;
  const job = state().flashBundled(true);
  await tick();
  mock.advance(5000);
  await job;
  assert.equal(state().flash?.stage, "error");
  assert.equal(flashView(state().flash, true).boardHint, "Hold BOOT, tap EN, release BOOT, then Retry.", "the BOOT/EN hint comes from the sentence");
  assert.equal(mock.world.paired, true, "a failed connect erases nothing");
  assert.deepEqual(mock.settings.esp, { gap: 20 });
}

// a page that connects in the middle of a flash gets its progress (the real backend sends one every 100 ms)
mock = await boot("flashing");
mock.advance(10_000); // the job is at 40 % of the app image and holds there
{
  const got: string[] = [];
  const off = await api.onFlashProgress((p) => got.push(`${p.stage}:${p.segment}`));
  assert.deepEqual(got, ["writing:firmware.bin"], "the first listener is told where the job is");
  off();
}

// --- the warm start the Latency and Log screens are reviewed with --------------------------------------------------------------
mock = await boot("streaming", { warm: 90 });
{
  const seconds = useLatency.getState().seconds;
  assert.ok(seconds.length >= 85 && seconds.length <= 90, `about 90 seconds of history arrive at the first listener (${seconds.length})`);
  assert.ok(seconds.every((s, i) => i === 0 || s.t > seconds[i - 1].t), "oldest first");
  assert.ok(seriesOf(seconds.slice(-120), 120).filled <= 120);
  const lines = useLog.getState().lines;
  assert.ok(lines.length >= 5, "and the first lines of the log");
  assert.ok(lines.some((l) => l.text === "bridge: start"), "the bridge start is in it");
  assert.ok(lines.some((l) => l.source === "esp32" && /procon-bridge .* boot/.test(l.text)), "with the ESP32's boot line");
  assert.ok(lines.every((l) => l.t <= Date.now() + 1000 && l.t >= Date.now() - 100_000), "stamped in the past, not in the future");
  assert.ok(lines.every((l, i) => i === 0 || l.t >= lines[i - 1].t), "oldest first");
  let again = 0;
  const off = await api.onLatency(() => again++);
  assert.equal(again, 0, "a second listener does not get the history again");
  off();
  mock.advance(1000);
  assert.equal(useLatency.getState().seconds.length, seconds.length + 1, "and the live seconds continue the history");
}
mock = await boot("streaming", { warm: 120, noisy: true });
{
  const seconds = useLatency.getState().seconds;
  assert.ok(seconds.some((s) => (s.esp?.refused ?? 0) > 0), "the page's noisy mode refuses a report now and then, for the graph's bars");
  assert.ok(useLog.getState().lines.some((l) => /refused/.test(l.text)), "and logs it");
}
mock = await boot("streaming");
{
  mock.advance(30_000);
  assert.ok(useLatency.getState().seconds.every((s) => (s.esp?.refused ?? 0) === 0), "without it nothing is refused (the other tests count on it)");
}
console.log("panels ok");
