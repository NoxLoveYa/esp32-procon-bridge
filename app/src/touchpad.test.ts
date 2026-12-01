/**
 * The touchpad joystick on the page's side, without a browser: the fake finger and its joystick maths (`mockTouch.ts`), the fake
 * backend's live frames and settings (the preview works with no hardware), and the store's path from an edit of `mapping.touchpad`
 * to the backend. `npm test` bundles and runs it.
 */
import assert from "node:assert/strict";
import type { LiveFrame, TouchCfg } from "./api";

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
const { MockBackend, transportOf, defaultSettings } = await import("./mock");
const { MockTouch, scriptFinger, combineSticks, touchBytes } = await import("./mockTouch");
const store = await import("./store");
const { useStore, useLive, useLatency, useLog, teardown, setSettingsValidator } = store;
const { validateSetting } = await import("./ui/settingsForm");
const { defaultTouchpad } = await import("./ui/touchForm");
const { PAD_H, PAD_W } = await import("./ui/touchCurve");

const state = () => useStore.getState();
const tick = (ms = 0) => new Promise<void>((r) => setTimeout(r, ms));
const near = (a: number, b: number, tol = 1e-9, why = "") => assert.ok(Math.abs(a - b) <= tol, `${why} ${a} vs ${b}`);
const DT = 1 / 30;
const FRAME_MS = 1000 / 30;

/** Joystick mode with nothing between the finger and the stick: linear, no deadzone, no smoothing. */
const plain = (over: Partial<TouchCfg> = {}): TouchCfg => ({
  ...defaultTouchpad(),
  mode: "joystick",
  curve: { kind: "linear" },
  deadzone: 0,
  smoothing_ms: 0,
  ...over,
});

// --- the fake finger: what the joystick maths makes of it ---------------------------------------------------------------------------------
{
  const t = new MockTouch();
  t.script = false;
  // landing: no jump
  t.touchAt(true, 0.1, 0.5);
  let f = t.step(0, DT, plain());
  assert.deepEqual(f.out, [0, 0], "a finger that lands is an anchor, not a speed");
  assert.equal(f.points[0][0], true);
  assert.deepEqual([f.points[0][2], f.points[0][3]], [192, 540], "pad units: 1920 x 1080");
  assert.deepEqual(f.points[1], [false, 0, 0, 0], "no second finger");
  assert.deepEqual(f.live, { out: [0, 0], m: 0, c: 0, speed: 0 });
  // a constant swipe of 1.5 pad widths per second is full deflection (96 pad units per 1/30 s)
  for (let k = 1; k <= 8; k++) {
    t.touchAt(true, 0.1 + 0.05 * k, 0.5);
    f = t.step(k * DT, DT, plain());
  }
  near(f.out[0], 1, 1e-9, "full deflection to the right");
  near(f.out[1], 0, 1e-12, "and nothing up or down");
  near(f.live!.speed, 1.5, 1e-9);
  near(f.live!.m, 1, 1e-9);
  near(f.live!.c, 1, 1e-9);
  // the finger lifts: the output decays by exp(-dt / release) and snaps to 0
  const before = f.out[0];
  t.touchAt(false, 0, 0);
  f = t.step(9 * DT, DT, plain({ release_ms: 40 }));
  near(f.out[0], before * Math.exp(-DT / 0.04), 1e-9, "release decay");
  assert.equal(f.points[0][0], false, "the finger is up");
  for (let k = 10; k < 30; k++) f = t.step(k * DT, DT, plain({ release_ms: 40 }));
  assert.deepEqual(f.out, [0, 0], "snapped to centre");
  // release 0: at once
  t.touchAt(true, 0.1, 0.5);
  t.step(31 * DT, DT, plain());
  t.touchAt(true, 0.2, 0.5);
  assert.ok(t.step(32 * DT, DT, plain()).out[0] > 0.9);
  t.touchAt(false, 0, 0);
  assert.deepEqual(t.step(33 * DT, DT, plain({ release_ms: 0 })).out, [0, 0], "release 0 stops it at once");
}
{
  // up is +y on the stick, and invert_y flips it; deadzone and the curve bend it; max deflection caps it
  const swipeUp = (cfg: TouchCfg) => {
    const t = new MockTouch();
    t.script = false;
    t.touchAt(true, 0.5, 0.9);
    t.step(0, DT, cfg);
    let f = t.step(0, DT, cfg);
    for (let k = 1; k <= 6; k++) {
      t.touchAt(true, 0.5, 0.9 - 0.05 * k * (PAD_W / PAD_H));
      f = t.step(k * DT, DT, cfg);
    }
    return f;
  };
  const up = swipeUp(plain());
  assert.ok(up.out[1] > 0.9 && Math.abs(up.out[0]) < 1e-9, `sliding up pushes the stick up: ${up.out}`);
  assert.ok(swipeUp(plain({ invert_y: true })).out[1] < -0.9, "invert Y");
  near(swipeUp(plain({ max_deflection: 0.4 })).out[1], 0.4, 1e-9, "the ceiling");
  assert.deepEqual(swipeUp(plain({ deadzone: 0.5, sensitivity: 0.2 })).out, [0, 0], "slower than the deadzone: nothing");
  assert.ok(swipeUp(plain({ curve: { kind: "power", exponent: 2 }, sensitivity: 0.5 })).out[1] < swipeUp(plain({ sensitivity: 0.5 })).out[1], "a power curve is gentler");
  // default mode: the maths runs for nothing, the frame carries no operating point and no contribution
  const d = swipeUp({ ...plain(), mode: "default" });
  assert.deepEqual(d.out, [0, 0]);
  assert.equal(d.live, null);
  assert.equal(d.points[0][0], true, "the finger itself is still reported");
}
{
  // a new touch is a new id
  const t = new MockTouch();
  t.script = false;
  t.touchAt(true, 0.2, 0.5);
  const a = t.step(0, DT, plain()).points[0][1];
  t.touchAt(false, 0, 0);
  t.step(DT, DT, plain());
  t.touchAt(true, 0.8, 0.5);
  const f = t.step(2 * DT, DT, plain());
  assert.notEqual(f.points[0][1], a, "a new id: no velocity across the jump");
  assert.deepEqual(f.out, [0, 0]);
}

// --- the script: swipes at different speeds that stay on the pad -----------------------------------------------------------------------------------
{
  let lifted = 0;
  let peak = 0;
  let prev: [number, number] | null = null;
  for (let t = 0; t < 13; t += 0.005) {
    const p = scriptFinger(t);
    if (!p) {
      lifted++;
      prev = null;
      continue;
    }
    assert.ok(p[0] >= 0 && p[0] <= 1 && p[1] >= 0 && p[1] <= PAD_H / PAD_W, `on the pad at ${t}: ${p}`);
    if (prev) peak = Math.max(peak, Math.hypot(p[0] - prev[0], p[1] - prev[1]) / 0.005);
    prev = p;
  }
  assert.ok(lifted > 0, "the finger lifts between swipes");
  near(peak, 1.5, 0.02, "the fastest swipe is 1.5 pad widths per second: it reaches full scale");
  assert.equal(scriptFinger(0)?.[0] !== undefined, true);
  near(scriptFinger(6.3 + 0.2)![0], scriptFinger(0.2)![0], 1e-12, "the script repeats every 6.3 s");
}

// --- joining the touchpad to the physical stick ------------------------------------------------------------------------------------------------------
assert.deepEqual(combineSticks([0.3, 0.1], [0, 0], "add"), [0.3, 0.1], "nothing to add: the physical vector, as it is");
assert.deepEqual(combineSticks([0.3, 0.1], [0.2, 0.1], "add"), [0.5, 0.2].map((v) => v) as [number, number]);
{
  const v = combineSticks([0.6, 0], [0.6, 0.6], "add");
  near(Math.hypot(v[0], v[1]), 1, 1e-12, "the sum is brought back to the unit circle");
  assert.deepEqual(combineSticks([0.6, 0], [0.3, 0.3], "max"), [0.6, 0], "max: the longer vector, whole");
  assert.deepEqual(combineSticks([0.1, 0], [0.3, 0.3], "max"), [0.3, 0.3]);
}

// --- the bytes of a touch point in a report ----------------------------------------------------------------------------------------------------------
for (const [active, id, x, y] of [[true, 5, 1919, 1079], [false, 0, 0, 0], [true, 127, 1, 1], [true, 1, 0x234, 0x567 & 0x3ff]] as [boolean, number, number, number][]) {
  const b = touchBytes([active, id, x, y]);
  // `TouchPoint::from_bytes`
  assert.deepEqual([(b[0] & 0x80) === 0, b[0] & 0x7f, b[1] | ((b[2] & 0x0f) << 8), (b[2] >> 4) | (b[3] << 4)], [active, id, x, y]);
}

// --- the fake backend: settings, live frames and the preview --------------------------------------------------------------------------------------------
async function boot(scenario: ConstructorParameters<typeof MockBackend>[0] = {}) {
  teardown();
  useLive.setState({ live: null });
  useLatency.setState({ seconds: [] });
  useLog.setState({ lines: [] });
  useStore.setState({ bridge: null, settings: null, schema: [], draft: {}, fieldErrors: {}, flash: null, notice: null, error: null, pairAsk: false });
  const mock = new MockBackend({ drive: false, ...scenario });
  mock.touch.script = false;
  useTransport(transportOf(mock));
  await state().init();
  return mock;
}

setSettingsValidator(validateSetting);
let mock = await boot();
assert.deepEqual(state().settings?.mapping.touchpad, defaultTouchpad(), "the settings start with the design's defaults");
assert.deepEqual(defaultSettings().mapping.touchpad, defaultTouchpad());
mock.advance(FRAME_MS * 2);
let live = useLive.getState().live as LiveFrame;
assert.equal(live.touch, null, "default mode: no operating point in the live frame");
assert.deepEqual(live.ps.touch, [[false, 0, 0, 0], [false, 0, 0, 0]], "no finger: both points inactive");

// an edit goes through the store to the backend, after the debounce, as one set_settings
const sent: Record<string, unknown>[] = [];
const realInvoke = mock.invoke.bind(mock);
mock.invoke = (cmd: string, args?: Record<string, unknown>) => {
  if (cmd === "set_settings") sent.push(args ?? {});
  return realInvoke(cmd, args);
};
state().editSetting("mapping.touchpad.mode", "joystick");
state().editSetting("mapping.touchpad.stick", "right");
state().editSetting("mapping.touchpad.curve", { kind: "linear" });
state().editSetting("mapping.touchpad.deadzone", 0);
state().editSetting("mapping.touchpad.smoothing_ms", 0);
assert.equal(state().settings?.mapping.touchpad.mode, "joystick", "the page shows the edit at once");
assert.equal(sent.length, 0, "and sends nothing yet");
await tick(store.SETTINGS_DEBOUNCE_MS + 60);
assert.equal(sent.length, 1, "five edits are one set_settings");
assert.equal(mock.settings.mapping.touchpad.mode, "joystick");
assert.deepEqual(mock.settings.mapping.touchpad.curve, { kind: "linear" });

// a finger dragged at 1.5 widths per second: the frames carry the points, the operating point, and the combined stick
const swipe = (m: InstanceType<typeof MockBackend>, frames: number, finger = true) => {
  const out: LiveFrame[] = [];
  const off = m.listen<LiveFrame>("live", (f) => out.push(f));
  for (let k = 0; k < frames; k++) {
    if (finger) m.touchAt(true, 0.1 + 0.05 * k, 0.5);
    m.advance(FRAME_MS);
  }
  off();
  return out;
};
const frames = swipe(mock, 10);
live = frames[frames.length - 1];
assert.ok(live.touch, "joystick mode: the live frame has the operating point");
near(live.touch!.speed, 1.5, 1e-6);
near(live.touch!.out[0], 1, 1e-6);
near(live.touch!.m, 1, 1e-6);
near(live.touch!.c, 1, 1e-6);
assert.equal(live.ps.touch[0][0], true, "the finger is in ps.touch");
assert.equal(live.ps.touch[1][0], false);
assert.ok(live.sw.rs[0] > 2048 + 1700, `the right stick is pushed right: ${live.sw.rs}`);
// the other stick is whatever the physical stick says: the same as in a backend with the default mode and no finger
const joystickAt = async (stick: "left" | "right") => {
  const m = await boot();
  state().editSetting("mapping.touchpad.mode", "joystick");
  state().editSetting("mapping.touchpad.stick", stick);
  state().editSetting("mapping.touchpad.curve", { kind: "linear" });
  state().editSetting("mapping.touchpad.deadzone", 0);
  state().editSetting("mapping.touchpad.smoothing_ms", 0);
  await tick(store.SETTINGS_DEBOUNCE_MS + 60);
  return swipe(m, 6);
};
const reference = (): LiveFrame[] => {
  const m = new MockBackend({ drive: false });
  m.touch.script = false;
  return swipe(m, 6, false);
};
{
  const [right, left, ref] = [await joystickAt("right"), await joystickAt("left"), reference()];
  assert.deepEqual(right[5].sw.ls, ref[5].sw.ls, "target right: the left stick is not touched");
  assert.notDeepEqual(right[5].sw.rs, ref[5].sw.rs, "and the right stick is");
  assert.deepEqual(left[5].sw.rs, ref[5].sw.rs, "target left: the right stick is not touched");
  assert.notDeepEqual(left[5].sw.ls, ref[5].sw.ls, "and the left stick is");
}

// the raw report carries the touch block at common +32, as a DualSense on USB has it
{
  mock = await boot();
  await api.setRawReport(true);
  mock.touchAt(true, 0.25, 0.5);
  const got = swipe(mock, 2);
  const raw = got[got.length - 1].raw!;
  const bytes = Array.from({ length: 64 }, (_, i) => parseInt(raw.slice(i * 2, i * 2 + 2), 16));
  const f = got[got.length - 1].ps.touch[0];
  assert.deepEqual([(bytes[33] & 0x80) === 0, bytes[33] & 0x7f, bytes[34] | ((bytes[35] & 0x0f) << 8), (bytes[35] >> 4) | (bytes[36] << 4)], [f[0], f[1], f[2], f[3]]);
  assert.equal(bytes[33 + 4] & 0x80, 0x80, "the second point is up");
}

// --- the click ---------------------------------------------------------------------------------------------------------------------------------------------------
{
  // the fake pad presses the touchpad button from 5.85 s to 6.3 s (slot 13 of 0.45 s)
  const at6 = async (over: Partial<TouchCfg>) => {
    mock = await boot();
    for (const [k, v] of Object.entries(over)) state().editSetting(`mapping.touchpad.${k}`, v);
    await tick(store.SETTINGS_DEBOUNCE_MS + 60);
    const got: LiveFrame[] = [];
    mock.listen<LiveFrame>("live", (f) => got.push(f));
    mock.advance(6000);
    return got[got.length - 1];
  };
  const CAPTURE = 0x20;
  const [LS, RS] = [0x08, 0x04];
  assert.equal(((await at6({})).ps.buttons >> 13) & 1, 1, "the pad holds the touchpad at 6 s");
  assert.equal((await at6({})).sw.buttons[1] & CAPTURE, CAPTURE, "default mode: Capture");
  assert.equal((await at6({ mode: "joystick" })).sw.buttons[1] & CAPTURE, CAPTURE, "joystick, click capture: Capture");
  const stick = await at6({ mode: "joystick", click: "stick", stick: "right" });
  assert.deepEqual([stick.sw.buttons[1] & CAPTURE, stick.sw.buttons[1] & RS], [0, RS], "click stick: a press of the right stick, no Capture");
  const left = await at6({ mode: "joystick", click: "stick", stick: "left" });
  assert.deepEqual([left.sw.buttons[1] & CAPTURE, left.sw.buttons[1] & LS], [0, LS], "and of the left one");
  const none = await at6({ mode: "joystick", click: "none" });
  assert.equal(none.sw.buttons[1] & (CAPTURE | LS | RS), 0, "click none: nothing");
  assert.equal((await at6({ click: "none" })).sw.buttons[1] & CAPTURE, CAPTURE, "default mode ignores the click setting: still Capture");
}

// --- refused edits -----------------------------------------------------------------------------------------------------------------------------------------------
mock = await boot();
const calls: string[] = [];
const invoke = mock.invoke.bind(mock);
mock.invoke = (cmd: string, args?: Record<string, unknown>) => {
  if (cmd === "set_settings") calls.push(cmd);
  return invoke(cmd, args);
};
state().editSetting("mapping.touchpad.sensitivity", 12);
assert.equal(state().fieldErrors["mapping.touchpad.sensitivity"], "touchpad.sensitivity must be 0.1..10, got 12", "Rust's own sentence");
assert.equal(state().settings?.mapping.touchpad.sensitivity, 1, "the value is not taken");
state().editSetting("mapping.touchpad.curve", { kind: "custom", points: [[0, 0], [0.5, 0.8], [0.6, 0.4], [1, 1]] });
assert.equal(state().fieldErrors["mapping.touchpad.curve"], "touchpad.curve: custom point y values must not decrease");
state().editSetting("mapping.touchpad.release_ms", 5000);
assert.ok(state().fieldErrors["mapping.touchpad.release_ms"]);
await tick(store.SETTINGS_DEBOUNCE_MS + 60);
assert.equal(calls.length, 0, "nothing was sent for any of them");
state().editSetting("mapping.touchpad.sensitivity", 3);
assert.equal(state().fieldErrors["mapping.touchpad.sensitivity"], undefined, "a good value clears the sentence");
// the backend refuses too (a page with an older or no validator): a toast with its sentence, and the page's copy goes back
{
  const bad = JSON.parse(JSON.stringify(mock.settings)) as typeof mock.settings;
  bad.mapping.touchpad.max_deflection = 0;
  await assert.rejects(api.setSettings(bad), (e: unknown) => e === "touchpad.max_deflection must be 0.1..1, got 0");
  bad.mapping.touchpad = { ...defaultTouchpad(), curve: { kind: "custom", points: [[0, 0.5]] } };
  await assert.rejects(api.setSettings(bad), (e: unknown) => e === "touchpad.curve: custom needs 2..8 points, got 1");
}
await tick(store.SETTINGS_DEBOUNCE_MS + 60);

// --- a drag is many edits of one path and one set_settings with the last ----------------------------------------------------------------------
mock = await boot();
const drags: Record<string, unknown>[] = [];
const inv = mock.invoke.bind(mock);
mock.invoke = (cmd: string, args?: Record<string, unknown>) => {
  if (cmd === "set_settings") drags.push(args ?? {});
  return inv(cmd, args);
};
state().editSetting("mapping.touchpad.curve", { kind: "custom", points: [[0, 0], [0.5, 0.25], [1, 1]] });
for (let i = 0; i < 40; i++) state().editSetting("mapping.touchpad.curve", { kind: "custom", points: [[0, 0], [0.5, 0.25 + i / 100], [1, 1]] });
await tick(store.SETTINGS_DEBOUNCE_MS + 60);
assert.equal(drags.length, 1, "one set_settings for the whole drag");
assert.deepEqual(mock.settings.mapping.touchpad.curve, { kind: "custom", points: [[0, 0], [0.5, 0.64], [1, 1]] }, "with the last position");
assert.deepEqual(state().settings?.mapping.touchpad.curve, mock.settings.mapping.touchpad.curve, "and the page agrees");

// a custom curve changes the operating point of the live frame: c is the curve's value
mock = await boot();
state().editSetting("mapping.touchpad.mode", "joystick");
state().editSetting("mapping.touchpad.deadzone", 0);
state().editSetting("mapping.touchpad.smoothing_ms", 0);
state().editSetting("mapping.touchpad.curve", { kind: "custom", points: [[0, 0], [0.5, 0.25], [1, 1]] });
await tick(store.SETTINGS_DEBOUNCE_MS + 60);
{
  // 0.75 widths per second: n = 0.5, so c = 0.25
  const got: LiveFrame[] = [];
  mock.listen<LiveFrame>("live", (f) => got.push(f));
  for (let k = 0; k < 8; k++) {
    mock.touchAt(true, 0.1 + 0.025 * k, 0.5);
    mock.advance(FRAME_MS);
  }
  const t = got[got.length - 1].touch!;
  near(t.m, 0.5, 1e-6);
  near(t.c, 0.25, 1e-6);
  near(t.out[0], 0.25, 1e-6);
}

// a scenario or a lifted finger leaves nothing behind
mock = await boot();
state().editSetting("mapping.touchpad.mode", "joystick");
await tick(store.SETTINGS_DEBOUNCE_MS + 60);
swipe(mock, 5);
mock.scenario("streaming");
{
  const got: LiveFrame[] = [];
  mock.listen<LiveFrame>("live", (f) => got.push(f));
  mock.advance(FRAME_MS * 2);
  assert.deepEqual(got[got.length - 1].touch?.out, [0, 0], "a new scenario starts with no finger");
  assert.equal(got[got.length - 1].ps.touch[0][0], false);
}
mock.dispose();

console.log("touchpad: ok");
