/**
 * The store against the fake backend, driven on virtual time (`mock.advance`): events fill the stores, the rings stop at their
 * size, a settings edit is validated and sent once after its debounce, the flash and the pairing flows run through their
 * states, and the fake backend itself reaches every UI state of the design at the designed rates.
 * `npm test` bundles and runs it.
 */
import assert from "node:assert/strict";

// A page without a window: the store only needs a localStorage.
const mem = new Map<string, string>();
(globalThis as unknown as { localStorage: Storage }).localStorage = {
  getItem: (k: string) => mem.get(k) ?? null,
  setItem: (k: string, v: string) => void mem.set(k, v),
  removeItem: (k: string) => void mem.delete(k),
  clear: () => mem.clear(),
  key: () => null,
  length: 0,
};

const { pickMock, useTransport, api } = await import("./api");
const { MockBackend, SCENARIOS, transportOf } = await import("./mock");
const store = await import("./store");
const { useStore, useLive, useLatency, useLog, setPath, basicValidator, loadUi, teardown, LATENCY_RING, LOG_RING } = store;
const { describe } = await import("./ui/phase");

const state = () => useStore.getState();
const tick = (ms = 0) => new Promise<void>((r) => setTimeout(r, ms));
/** Lets the promises of the store's calls settle, then runs virtual time. */
async function run(mock: InstanceType<typeof MockBackend>, ms: number) {
  await tick();
  mock.advance(ms);
  await tick();
}

async function boot(scenario: (typeof SCENARIOS)[number][0] = "streaming") {
  teardown();
  useLive.setState({ live: null });
  useLatency.setState({ seconds: [] });
  useLog.setState({ lines: [] });
  useStore.setState({ bridge: null, settings: null, schema: [], draft: {}, fieldErrors: {}, flash: null, notice: null, error: null, pairAsk: false });
  const mock = new MockBackend({ drive: false, scenario });
  useTransport(transportOf(mock));
  await state().init();
  return mock;
}

// --- which backend runs ---------------------------------------------------------------------------------------------------
assert.equal(pickMock(undefined), true, "no page: the fake backend");
assert.equal(pickMock({ location: { search: "" } }), true, "a plain browser has no Tauri");
assert.equal(pickMock({ location: { search: "?mock" }, __TAURI_INTERNALS__: {} }), true, "?mock forces it inside Tauri too");
assert.equal(pickMock({ location: { search: "?mock=1&scenario=idle" }, __TAURI__: {} }), true);
assert.equal(pickMock({ location: { search: "" }, __TAURI_INTERNALS__: {} }), false, "inside Tauri 2 the real backend");
assert.equal(pickMock({ location: { search: "?mocking" }, __TAURI__: {} }), false, "only the word mock counts");

// --- the start: the initial reads fill the store ---------------------------------------------------------------------------
let mock = await boot();
assert.equal(state().bridge?.phase, "streaming", "get_state is read");
assert.equal(state().settings?.mapping.layout, "positional", "get_settings is read");
assert.deepEqual(state().schema.map((k) => k.name), ["gap", "mode", "gyro", "sniff"], "the schema is read");
assert.equal(state().firmware?.bundled?.version, "0.4.0", "firmware_info is read");
assert.equal(state().autostart, false);
assert.equal(state().ui.section, "overview");

// init is idempotent: a second call does not listen twice
let events = 0;
const off = await api.onLatency(() => events++);
await state().init();
mock.advance(1000);
assert.equal(events, 1, "one latency event per second");
assert.equal(useLatency.getState().seconds.length, 1, "and one entry in the store, not two");
off();

// --- designed rates ----------------------------------------------------------------------------------------------------------
{
  let live = 0;
  let latency = 0;
  const offs = [await api.onLive(() => live++), await api.onLatency(() => latency++)];
  mock.advance(10_000);
  assert.ok(live >= 299 && live <= 301, `live runs at 30 Hz (got ${live} in 10 s)`);
  assert.equal(latency, 10, "latency runs at 1 Hz");
  offs.forEach((f) => f());
}
{
  const batches: number[] = [];
  const o = await api.onBridgeLog((l) => batches.push(l.length));
  mock.invoke("request_status");
  mock.invoke("request_status");
  mock.advance(300);
  assert.equal(batches.length, 1, "log lines are batched");
  assert.equal(batches[0], 2, "into one batch");
  mock.advance(10_000);
  assert.equal(batches.length, 1, "no empty batches");
  o();
}
{
  let changes = 0;
  const o = await api.onBridgeState(() => changes++);
  mock.advance(5000);
  assert.equal(changes, 0, "bridge-state is sent on change only (a steady stream sends none)");
  o();
}

// --- live frames: the pad moves, the Switch values follow -------------------------------------------------------------------
mock.advance(2000);
{
  const live = useLive.getState().live;
  assert.ok(live, "live frames arrive in useLive");
  const seen = new Set<string>();
  const hats = new Set<number>();
  for (let i = 0; i < 300; i++) {
    mock.advance(100);
    const f = useLive.getState().live!;
    seen.add(`${f.ps.lx},${f.ps.ly}`);
    hats.add(f.ps.hat);
    assert.ok(f.sw.ls[0] >= 0 && f.sw.ls[0] <= 4095 && f.sw.ls[1] >= 0 && f.sw.ls[1] <= 4095, "Switch sticks stay in the 12-bit range");
    assert.ok(f.ps.lx >= 0 && f.ps.lx <= 255);
  }
  assert.ok(seen.size > 50, "the left stick moves");
  assert.ok(hats.has(8) && hats.size >= 8, "the d-pad walks through its directions");
  assert.equal(useLive.getState().live!.raw, null, "no raw report while the expander is closed");
  state().setRawOpen(true);
  await tick();
  mock.advance(100);
  assert.match(useLive.getState().live!.raw ?? "", /^01[0-9a-f]{126}$/, "the raw report (64 bytes of hex) comes once the expander is open");
  state().setRawOpen(false);
  await tick();
  assert.equal(state().ui.rawOpen, false);
  assert.equal(JSON.parse(mem.get("procon-bridge") ?? "{}").rawOpen, undefined, "the raw expander is not saved");
}

// --- the rings ----------------------------------------------------------------------------------------------------------------
mock = await boot();
mock.advance(LATENCY_RING * 1000 + 30_000);
assert.equal(useLatency.getState().seconds.length, LATENCY_RING, "the latency ring stops at 120 seconds");
{
  const s = useLatency.getState().seconds;
  assert.ok(s[s.length - 1].t > s[0].t, "oldest first");
  assert.ok(s.every((x) => x.rtt_ms !== null && x.esp !== null), "a linked bridge reports rtt and ESP32 stats");
  assert.ok(s.every((x) => x.pad_rate >= 245 && x.pad_rate <= 255 && x.pc_ms!.mean < 0.05), "pad rate near 250 and PC time near 0.03 ms");
}
for (let i = 0; i < LOG_RING + 100; i++) {
  mock.invoke("request_status");
  mock.advance(250);
}
assert.equal(useLog.getState().lines.length, LOG_RING, "the log ring stops at 500 lines");

// --- the log: `get_log` is read before the events, and nothing shows twice ----------------------------------------------------
{
  // a page opened late: the lines logged before it listened come from get_log
  const early = new MockBackend({ drive: false });
  early.invoke("request_status");
  early.invoke("request_status");
  early.advance(300);
  teardown();
  useLog.setState({ lines: [] });
  useTransport(transportOf(early));
  await state().init();
  const before = ((await early.invoke("get_log")) as unknown[]).length;
  assert.ok(before >= 2, "the mock logged the start and the two requests");
  assert.equal(useLog.getState().lines.length, before, "the lines logged before the page listened are read with get_log");
  early.invoke("request_status");
  early.advance(300);
  assert.equal(useLog.getState().lines.length, before + 1, "and the events go on after them, once each");
}
{
  // Rust puts a line in the ring before it sends the event: the snapshot already holds a line that arrives again as an event,
  // and a batch can come while get_log is still on its way
  const line = (t: number, text: string) => ({ t, source: "app" as const, text });
  const handlers = new Map<string, (p: never) => void>();
  const fake = {
    invoke: async (cmd: string) => {
      if (cmd !== "get_log") throw "not needed here";
      handlers.get("bridge-log")?.([line(2, "b"), line(4, "d")] as never); // in flight
      return [line(1, "a"), line(2, "b"), line(3, "c")];
    },
    listen: async (event: string, cb: (p: never) => void) => {
      handlers.set(event, cb);
      return () => void handlers.delete(event);
    },
    window: (await import("./mock")).MOCK_WINDOW,
  };
  teardown();
  useLog.setState({ lines: [] });
  useTransport(fake as unknown as import("./api").Transport);
  await state().init();
  const texts = () => useLog.getState().lines.map((l) => l.text).join("");
  assert.equal(texts(), "abcd", "the snapshot first, the in-flight batch without the line the snapshot has");
  handlers.get("bridge-log")!([line(3, "c"), line(5, "e")] as never);
  assert.equal(texts(), "abcde", "a line of the snapshot that is sent as an event later is dropped once");
  handlers.get("bridge-log")!([line(5, "e")] as never);
  assert.equal(texts(), "abcdee", "a real repeat after that is kept");
  useStore.setState({ error: null });
}

// --- settings: validated before anything is sent, sent once after the debounce ------------------------------------------------
mock = await boot();
const sent: unknown[] = [];
const realSet = mock.invoke.bind(mock);
mock.invoke = (cmd: string, args?: Record<string, unknown>) => {
  if (cmd === "set_settings") sent.push(args);
  return realSet(cmd, args);
};

assert.equal(basicValidator("mapping.deadzone", 0.9, []), "The deadzone must be at least 0 and below 0.9.", "0.9 is rejected");
assert.equal(basicValidator("mapping.deadzone", 0.89, []), null);
assert.equal(basicValidator("mapping.deadzone", 0, []), null);
assert.equal(basicValidator("mapping.deadzone", -0.01, []) === null, false);
assert.equal(basicValidator("mapping.trigger_threshold", 256, []) === null, false, "256 is rejected");
assert.equal(basicValidator("mapping.trigger_threshold", 255, []), null);
assert.equal(basicValidator("mapping.trigger_threshold", 0, []), null);
assert.equal(basicValidator("mapping.trigger_threshold", 12.5, []) === null, false, "a fraction is rejected");
{
  const schema = state().schema;
  assert.equal(basicValidator("esp.gap", 0, schema) === null, false, "gap 0 is below its minimum");
  assert.equal(basicValidator("esp.gap", 1, schema), null);
  assert.equal(basicValidator("esp.gap", 100, schema), null);
  assert.equal(basicValidator("esp.gap", 101, schema) === null, false);
  assert.equal(basicValidator("esp.gyro", 2, schema), null);
  assert.equal(basicValidator("esp.gyro", 3, schema) === null, false);
  assert.equal(basicValidator("esp.nope", 1, schema) === null, false, "an unknown key");
  assert.equal(basicValidator("esp.gap", undefined, schema), null, "undefined means: back to the firmware default");
}

state().editSetting("mapping.deadzone", 0.95);
assert.ok(state().fieldErrors["mapping.deadzone"], "an invalid edit sets a field error");
assert.equal(state().settings!.mapping.deadzone, 0, "and does not change the settings");
assert.deepEqual(state().draft, {}, "nor the draft");
await tick(300);
assert.equal(sent.length, 0, "and nothing is sent");

state().editSetting("mapping.deadzone", 0.1);
state().editSetting("mapping.deadzone", 0.12);
state().editSetting("mapping.trigger_threshold", 40);
assert.equal(state().fieldErrors["mapping.deadzone"], undefined, "a valid edit clears the field error");
assert.equal(state().settings!.mapping.deadzone, 0.12, "the value shows at once");
assert.equal(sent.length, 0, "but is not sent before the debounce");
await tick(store.SETTINGS_DEBOUNCE_MS + 60);
assert.equal(sent.length, 1, "three edits make one set_settings");
assert.equal((sent[0] as { settings: { mapping: { deadzone: number; trigger_threshold: number } } }).settings.mapping.deadzone, 0.12);
assert.equal((sent[0] as { settings: { mapping: { trigger_threshold: number } } }).settings.mapping.trigger_threshold, 40);
assert.deepEqual(state().draft, {}, "the draft is empty after the send");
assert.equal(mock.settings.mapping.deadzone, 0.12, "the backend has it");

state().editSetting("esp.gap", 12);
await state().commitSettings();
assert.equal(mock.settings.esp.gap, 12, "commitSettings sends at once");
assert.equal(state().bridge!.config.find((c) => c.key === "gap")!.desired, 12, "and the bridge state shows the desired value");
state().resetEspKey("gap");
await state().commitSettings();
assert.equal("gap" in mock.settings.esp, false, "a reset key leaves the esp map: the firmware default applies");

// Rust may refuse what the page accepted: its sentence becomes a toast and the store goes back to the backend's copy
mock.invoke = (cmd, args) => (cmd === "set_settings" ? Promise.reject("The backend says no.") : realSet(cmd, args));
state().editSetting("mapping.deadzone", 0.3);
await state().commitSettings();
assert.equal(state().notice, "The backend says no.", "a refusal is shown");
assert.equal(state().settings!.mapping.deadzone, 0.12, "and the store returns to what the backend holds");
mock.invoke = realSet;

assert.deepEqual(setPath({ a: { b: 1, c: 2 } }, "a.b", 5), { a: { b: 5, c: 2 } }, "setPath copies");
assert.deepEqual(setPath({ a: { b: 1, c: 2 } }, "a.b", undefined), { a: { c: 2 } }, "setPath removes on undefined");
const orig = { a: { b: 1 } };
setPath(orig, "a.b", 2);
assert.equal(orig.a.b, 1, "setPath leaves the original alone");

// the layout from the live view is a normal settings edit
state().editSetting("mapping.layout", "label");
await state().commitSettings();
assert.equal(mock.settings.mapping.layout, "label");
mock.advance(1000);
assert.ok(useLive.getState().live!.sw.buttons.length === 3, "Switch buttons are the three bytes");

// --- the UI preferences ---------------------------------------------------------------------------------------------------------
state().setSection("latency");
state().setGraphSpan(120);
assert.deepEqual(JSON.parse(mem.get("procon-bridge")!), { section: "latency", graphSpan: 120 }, "section and graph span are saved");
assert.deepEqual([loadUi().section, loadUi().graphSpan, loadUi().rawOpen], ["latency", 120, false], "and loaded");
mem.set("procon-bridge", "not json");
assert.deepEqual(loadUi(), { section: "overview", rawOpen: false, graphSpan: 60 }, "corrupt data gives the defaults");
mem.set("procon-bridge", JSON.stringify({ section: "nope", graphSpan: 5 }));
assert.deepEqual([loadUi().section, loadUi().graphSpan], ["overview", 60], "unknown values give the defaults");
state().setSection("overview");

// --- every UI state of the design is reachable, and reads as the design says ------------------------------------------------------
const expect: Record<string, { phase: string; headline: RegExp; action: string | null }> = {
  streaming: { phase: "streaming", headline: /^Streaming · player 1$/, action: "stop" },
  stalled: { phase: "streaming", headline: /^Streaming/, action: "stop" },
  omega: { phase: "streaming", headline: /^Streaming/, action: "stop" },
  idle: { phase: "ready", headline: /^ESP32 ready, Switch not connected/, action: "pair" },
  pairing: { phase: "ready", headline: /^Discoverable: on the Switch 2/, action: "cancel-pair" },
  connecting: { phase: "ready", headline: /^Connecting to the Switch/, action: null },
  handshake: { phase: "ready", headline: /^Handshake with the Switch/, action: null },
  stopped: { phase: "stopped", headline: /^Stopped$/, action: "start" },
  "no-esp": { phase: "searching", headline: /^No ESP32 found/, action: null },
  "port-busy": { phase: "searching", headline: /^COM5 is used by another program$/, action: "retry" },
  "no-firmware": { phase: "link-open", headline: /^The board answers but runs no bridge firmware$/, action: "flash" },
  outdated: { phase: "streaming", headline: /^The ESP32 firmware is older than this app$/, action: "flash" },
  "no-controller": { phase: "ready", headline: /^No controller: connect the SCUF receiver in PS5 mode/, action: null },
  flashing: { phase: "flashing", headline: /^Flashing firmware: do not unplug the board$/, action: null },
  error: { phase: "error", headline: /^The controller thread stopped/, action: "retry" },
};
assert.deepEqual(SCENARIOS.map(([n]) => n).sort(), Object.keys(expect).sort(), "every scenario is checked");
for (const [name] of SCENARIOS) {
  mock = await boot(name);
  const b = state().bridge!;
  const want = expect[name];
  const v = describe(b);
  assert.equal(b.phase, want.phase, `${name}: phase`);
  assert.match(v.headline, want.headline, `${name}: headline`);
  assert.equal(v.action?.kind ?? null, want.action, `${name}: action`);
  mock.dispose();
}
// the details behind some of them
mock = await boot("omega");
assert.deepEqual([state().bridge!.controller!.vid, state().bridge!.controller!.rumble, state().bridge!.controller!.calibration], [0x1b1c, false, "nominal"], "Omega: no rumble, nominal scales");
mock = await boot("stalled");
mock.advance(500);
assert.equal(useLive.getState().live!.stalled, true, "stalled: the badge flag");
assert.deepEqual(useLive.getState().live!.imu.gyro, [0, 0, 0], "stalled: gyro is 0");
mock = await boot("no-controller");
mock.advance(2000);
assert.equal(useLive.getState().live, null, "no controller: no live frames");
assert.match(state().bridge!.controller_hint ?? "", /PC mode/, "no controller: the PC-mode hint");
mock = await boot("no-esp");
mock.advance(2000);
assert.ok(useLatency.getState().seconds.every((s) => s.rtt_ms === null && s.esp === null), "no link: no rtt and no ESP32 stats, the pad is still measured");

// --- start, stop and the walk through the states -----------------------------------------------------------------------------------
mock = await boot("stopped");
assert.equal(state().bridge!.running, false);
mock.advance(2000);
assert.equal(useLive.getState().live, null, "stopped: nothing is read");
await state().start();
await run(mock, 0);
assert.equal(state().bridge!.phase, "searching", "start: searching first");
assert.ok(state().bridge!.controller, "the pad is open as soon as the bridge runs");
await run(mock, 600);
assert.equal(state().bridge!.phase, "link-open", "then the link opens");
await run(mock, 600);
assert.deepEqual([state().bridge!.phase, state().bridge!.esp!.status!.state], ["ready", 2], "first STATUS: the paired Switch is reconnecting");
await run(mock, 1300);
assert.equal(state().bridge!.esp!.status!.state, 3, "handshake");
await run(mock, 1300);
assert.deepEqual([state().bridge!.phase, state().bridge!.esp!.status!.leds], ["streaming", 1], "streaming with player LED 1");
assert.ok(useLive.getState().live, "live frames flow");
await state().stop();
await run(mock, 0);
assert.deepEqual([state().bridge!.phase, state().bridge!.controller, state().bridge!.esp], ["stopped", null, null], "stop releases both devices");
assert.equal(useLive.getState().live, null, "and the live view empties");

// retry = stop + start
mock = await boot("error");
await state().retry();
await run(mock, 0);
assert.equal(state().bridge!.error, null, "Retry clears the error");
assert.equal(state().bridge!.running, true);

// --- pairing --------------------------------------------------------------------------------------------------------------------------
mock = await boot("idle");
state().askPair(true);
assert.equal(state().pairAsk, true);
await state().pair();
assert.equal(state().pairAsk, false, "pair closes the question");
await run(mock, 0);
assert.equal(state().bridge!.pairing.step, "asking");
await run(mock, 900);
assert.deepEqual([state().bridge!.pairing.step, state().bridge!.esp!.status!.state], ["discoverable", 1], "discoverable is STATUS 1");
await state().cancelPair();
await run(mock, 0);
assert.deepEqual([state().bridge!.pairing.step, state().bridge!.esp!.status!.state], ["idle", 0], "Cancel returns to idle");
await state().pair();
await run(mock, 900 + 4100);
assert.deepEqual([state().bridge!.pairing.step, state().bridge!.esp!.status!.state], ["connecting", 2], "STATUS 2");
await run(mock, 1300);
assert.equal(state().bridge!.esp!.status!.state, 3, "STATUS 3");
await run(mock, 1300);
assert.deepEqual([state().bridge!.pairing.step, state().bridge!.esp!.status!.state, state().bridge!.esp!.status!.leds, state().bridge!.phase], ["done", 4, 1, "streaming"], "done at 4 with the player LED");
await run(mock, 3100);
assert.equal(state().bridge!.pairing.step, "idle", "the done message goes away");

// --- the tray's "Pair with a Switch…" (the `show-pairing` event) ---------------------------------------------------------------------
mock = await boot("idle");
state().setSection("latency");
mock.showPairing();
assert.equal(state().ui.section, "overview", "the page goes to the section that has the Switch card");
assert.equal(state().pairAsk, true, "and asks before it pairs");
await run(mock, 2000);
assert.equal(state().bridge!.pairing.step, "idle", "nothing is paired before the answer: the Switch is not forgotten");
assert.equal(mock.world.paired, false, "(idle scenario: not paired to begin with)");
state().askPair(false);
assert.equal(state().pairAsk, false, "Cancel closes the question");
await run(mock, 2000);
assert.equal(state().bridge!.pairing.step, "idle", "and still nothing happened");
mock.showPairing();
await state().pair();
await run(mock, 0);
assert.equal(state().bridge!.pairing.step, "asking", "the answer Pair starts the pairing");
// a pairing already under way is shown, not asked about again (asking and confirming would forget the Switch a second time)
mock = await boot("pairing");
mock.showPairing();
assert.equal(state().pairAsk, false, "a running pairing is not offered again");
assert.equal(state().ui.section, "overview");
// no pairing while the firmware is flashed
mock = await boot("flashing");
state().dismissNotice();
mock.showPairing();
assert.equal(state().pairAsk, false, "no question while flashing");
assert.match(state().notice ?? "", /flashed/, "the page says why");
mock.dispose();
state().setSection("overview");
// the page stops listening on teardown
{
  const quiet = await boot("idle");
  teardown();
  quiet.showPairing();
  assert.equal(state().pairAsk, false, "no listener after teardown");
}

// --- the page's copy of the settings follows Rust (the `settings-changed` event) ---------------------------------------------------------
mock = await boot("streaming");
assert.equal(state().settings!.app.auto_start_bridge, true);
await state().stop();
assert.equal(state().settings!.app.auto_start_bridge, false, "Stop: the page's copy has the saved wish at once, without a read");
state().editSetting("mapping.deadzone", 0.2);
await state().commitSettings();
assert.equal(mock.settings.app.auto_start_bridge, false, "a later edit does not send the old wish back: the Stop stays");
assert.equal(mock.settings.mapping.deadzone, 0.2, "the edit itself was saved");
await state().start();
assert.equal(state().settings!.app.auto_start_bridge, true, "Start: the same");
// a change of Rust's that lands while an edit waits for its debounce: the edit stays, and so do a removed key and Rust's change
await state().commitSettings();
state().editSetting("esp.gap", 12);
await state().commitSettings();
state().editSetting("mapping.trigger_threshold", 77); // not sent yet
state().resetEspKey("gap"); // a removal, not sent yet
await mock.invoke("stop_bridge");
assert.equal(state().settings!.app.auto_start_bridge, false, "Rust's change is taken");
assert.equal(state().settings!.mapping.trigger_threshold, 77, "an edit not yet sent is not undone by it");
assert.equal("gap" in state().settings!.esp, false, "nor is a key reset but not yet sent");
await state().commitSettings();
assert.deepEqual(
  [mock.settings.app.auto_start_bridge, mock.settings.mapping.trigger_threshold, "gap" in mock.settings.esp],
  [false, 77, false],
  "the one send has the edits and Rust's change",
);
// what only the shell sets: the port chosen, and the port the board answered on, are not undone by a stale copy
await state().selectPort("COM5");
assert.equal(state().settings!.devices.port, "COM5");
const stale = JSON.parse(JSON.stringify(state().settings!)) as import("./api").Settings;
await state().selectPort(null);
assert.equal(state().settings!.devices.port, null);
const answered = await api.setSettings({ ...stale, mapping: { ...stale.mapping, trigger_threshold: 90 } });
assert.equal(answered.devices.port, null, "a stale port in set_settings does not undo select_port");
assert.equal(answered.mapping.trigger_threshold, 90, "the rest of it is saved");

// --- flashing ----------------------------------------------------------------------------------------------------------------------------
mock = await boot("no-firmware");
const stages: string[] = [];
const offFlash = await api.onFlashProgress((p) => stages.push(p.stage));
const flashed = state().flashBundled(false);
await tick();
assert.equal(state().bridge!.phase, "flashing", "the bridge state says flashing");
assert.equal(describe(state().bridge!).headline, "Flashing firmware: do not unplug the board");
assert.equal(state().bridge!.esp, null, "the port is closed while flashing");
mock.advance(20_000);
await flashed;
assert.deepEqual([...new Set(stages)], ["connecting", "writing", "verifying", "resetting", "done"], "stages in order, no erase without the box");
await tick(); // firmware_info is read again after the "done" event
assert.equal(state().flash?.stage, "done", "the store keeps the last progress");
assert.equal(state().firmware?.device, "0.4.0", "the device version is known after a flash");
assert.notEqual(state().bridge!.phase, "flashing", "flashing ends");
// progress is at most 10 Hz
{
  mock = await boot("no-firmware");
  const times: number[] = [];
  const o = await api.onFlashProgress(() => times.push(mock.now));
  const p = state().flashBundled(true);
  await tick();
  mock.advance(20_000);
  await p;
  const gaps = times.slice(1).map((t, i) => t - times[i]).filter((g) => g > 0);
  assert.ok(Math.min(...gaps) >= 100, `flash-progress is at most 10 Hz (shortest gap ${Math.min(...gaps)} ms)`);
  o();
}
offFlash();

// a refused flash (board does not reach the ROM) shows the BOOT/EN hint
mock = await boot("no-firmware");
mock.world.flashFails = true;
const failing = state().flashBundled(false);
await tick();
mock.advance(5000);
await failing;
assert.equal(state().flash?.stage, "error");
assert.match(state().flash?.message ?? "", /Hold BOOT, tap EN, release BOOT, then Retry/);
assert.match(state().notice ?? "", /Hold BOOT/);
// a second flash while one runs is refused
mock = await boot("flashing");
await state().flashBundled(false);
assert.match(state().notice ?? "", /already running/, "one flash at a time");

// --- the rest of the commands ---------------------------------------------------------------------------------------------------------
mock = await boot();
await state().setAutostart(true);
assert.equal(state().autostart, true);
await state().resetEsp();
assert.deepEqual(state().settings!.esp, {});
await state().selectPort("COM5");
assert.equal(state().settings!.devices.port, "COM5");
await state().selectPort(null);
assert.equal(state().settings!.devices.port, null, "null is auto");
mock.advance(5000);
await state().resetLatency();
assert.equal(useLatency.getState().seconds.length, 0);
assert.deepEqual(await api.getLatencySummary(), ["no samples yet"]);
mock.advance(3000);
assert.match((await api.getLatencySummary())[0], /^summary over 3 s$/);
await api.pickFirmware().then((p) => assert.match(p!, /esp32dev$/));
await assert.rejects(
  api.setSettings({ ...state().settings!, mapping: { ...state().settings!.mapping, deadzone: 0.9 } }),
  /deadzone/i,
  "the backend validates too",
);

// a failed command becomes a toast
mock = await boot("flashing");
await state().stop();
assert.match(state().notice ?? "", /flash is running/, "a refused command shows its sentence");
const seq = state().noticeSeq;
state().say("again");
assert.equal(state().noticeSeq, seq + 1, "every notice is a new toast");
state().dismissNotice();
assert.equal(state().notice, null);

console.log("store ok");
process.exit(0);
