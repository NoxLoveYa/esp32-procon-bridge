import type {
  BridgeState,
  ConfigKeyDef,
  EspStats,
  FirmwareManifest,
  FlashProgress,
  LatencySecond,
  LiveFrame,
  LogLine,
  PadInfo,
  PageEnv,
  PortInfo,
  Settings,
  SwitchState,
  Transport,
  WindowControls,
} from "./api";
import { PS_BIT, type PadButton } from "./ui/pad";

/**
 * The fake backend (docs/APP-DESIGN.md section 10.4). It is a small Rust supervisor in miniature: a world (which devices are
 * plugged in), the user's wish (running), and a state machine with timers that walks the same states and emits the same
 * events at the same rates as the real bridge: `live` at 30 Hz, `latency` at 1 Hz, `bridge-log` batched at 4 Hz,
 * `flash-progress` at 10 Hz, `bridge-state` on change only.
 *
 * Time is virtual: `advance(ms)` runs everything due. In the browser a timer drives it with the real clock; tests call
 * `advance` themselves and so run without waiting.
 *
 * Every UI state of the design can be reached from the page with `?mock&scenario=<name>` or from the Mock panel (the
 * names in `SCENARIOS`), and from the console with `__mock.scenario("pairing")`.
 */

export const SCENARIOS = [
  ["streaming", "Streaming"],
  ["stalled", "Streaming, IMU stalled"],
  ["omega", "SCUF Omega receiver (no rumble)"],
  ["idle", "ESP32 ready, Switch not paired (status 0)"],
  ["pairing", "Pairing: discoverable (status 1)"],
  ["connecting", "Connecting (status 2)"],
  ["handshake", "Handshake (status 3)"],
  ["stopped", "Stopped"],
  ["no-esp", "No ESP32 found"],
  ["port-busy", "COM port used by another program"],
  ["no-firmware", "Board without bridge firmware"],
  ["outdated", "Firmware older than the app"],
  ["no-controller", "No controller (receiver in PC mode)"],
  ["flashing", "Flashing firmware"],
  ["error", "Error"],
] as const;

export type ScenarioName = (typeof SCENARIOS)[number][0];

export interface World {
  pad: PadInfo | null;
  /** Rumble motors and calibration follow the pad. */
  omega: boolean;
  hint: string | null;
  port: "ok" | "none" | "busy" | "no-firmware";
  outdated: boolean;
  /** The Switch knows this pad: a link that comes up reconnects without pairing. */
  paired: boolean;
  stalled: boolean;
  /** The next flash fails to reach the ROM bootloader. */
  flashFails: boolean;
}

const DUALSENSE: PadInfo = { path: "\\\\?\\hid#vid_054c&pid_0ce6&col01#mock", name: "DualSense Wireless Controller", vid: 0x054c, pid: 0x0ce6, bus: "usb" };
const OMEGA: PadInfo = { path: "\\\\?\\hid#vid_1b1c&pid_3a29&col01#mock", name: "SCUF Omega receiver", vid: 0x1b1c, pid: 0x3a29, bus: "usb" };
const PORT: PortInfo = { name: "COM5", vid: 0x10c4, pid: 0xea60, description: "Silicon Labs CP210x USB to UART Bridge", serial: "0001" };
const PC_MODE_HINT = "The SCUF receiver is in PC mode: switch it to PS5 mode for gyro.";

const FW_VERSION = "0.4.0";
const MANIFEST: FirmwareManifest = {
  version: FW_VERSION,
  git: "a1b2c3d",
  chip: "esp32",
  flash_size: "4MB",
  segments: [
    { file: "bootloader.bin", offset: 0x1000, sha256: "9f2c0e7a51d4b8a63c1f0d92e47b5a8860c3de14f7a29b0e5d68c13a47f2b9d0" },
    { file: "partitions.bin", offset: 0x8000, sha256: "5b1e44c0a97d3f28e6b0a41c9d57e2f38a60c4b1d9e7f5a32c80b6d14e9a7c53" },
    { file: "firmware.bin", offset: 0x10000, sha256: "c3a87d51e0f2946b8d1c5a73e9f04b26a8d3c7e1f5902b64a0d8e3c7b15f9a42" },
  ],
};
const SEGMENT_BYTES: [string, number][] = [["bootloader.bin", 25_000], ["partitions.bin", 3_072], ["firmware.bin", 880_000]];

export const SCHEMA: ConfigKeyDef[] = [
  { id: 1, name: "gap", min: 1, max: 100, label: "Report gap", help: "Minimum time between reports sent to the Switch, in milliseconds.", options: [], applies: "immediately" },
  { id: 2, name: "mode", min: 0, max: 1, label: "Send mode", help: "Fixed cadence, or one report per controller report.", options: [[0, "Fixed cadence"], [1, "On arrival"]], applies: "immediately" },
  { id: 3, name: "gyro", min: 0, max: 2, label: "Gyro scaling", help: "When the gyro is scaled down to fit the Switch.", options: [[0, "Off"], [1, "Above 15 ms"], [2, "Always"]], applies: "immediately" },
  { id: 4, name: "sniff", min: 0, max: 1, label: "Power saving", help: "Allow Bluetooth sniff mode: saves power, adds latency.", options: [[0, "Off (lowest latency)"], [1, "Allowed (power saving)"]], applies: "next-connection" },
];

/** What the mock ESP32 reports for a key nobody set: its "config.h". */
const FIRMWARE_DEFAULT: Record<string, number> = { gap: 8, mode: 0, gyro: 1, sniff: 0 };

export const defaultSettings = (): Settings => ({
  version: 1,
  mapping: { layout: "positional", deadzone: 0, trigger_threshold: 30, rumble: true },
  esp: {},
  devices: { port: null, pad: null, vidpid: null, format: null, last_port: null },
  app: { auto_start_bridge: true, close_to_tray: true, measure_in_background: false, autostart_defaulted: true },
});

const baseWorld = (): World => ({ pad: DUALSENSE, omega: false, hint: null, port: "ok", outdated: false, paired: true, stalled: false, flashFails: false });

type Stage = "off" | "searching" | "link-open" | "ready";
type Tag = "link" | "pair" | "flash";
interface Task {
  at: number;
  tag: Tag;
  fn: () => void;
}

interface FlashRun {
  erase: boolean;
  resolve: () => void;
  reject: (why: string) => void;
}

// --- the pad waveform --------------------------------------------------------------------------------------------------

const BUTTON_ORDER: PadButton[] = ["cross", "circle", "square", "triangle", "l1", "r1", "l2", "r2", "create", "options", "l3", "r3", "ps", "touchpad"];

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
const byte = (v: number) => clamp(Math.round(v), 0, 255);

/** pc/convert.py `_axis` then `stick_to_switch` with deadzone 0, for the fake pad. */
function toSwitch(x: number, y: number): [number, number] {
  const ax = (v: number) => (v >= 128 ? (v - 128) / 127 : (v - 128) / 128);
  let nx = ax(x);
  let ny = 0 - ax(y);
  const m2 = nx * nx + ny * ny;
  if (m2 > 1) {
    const k = 1 / Math.sqrt(m2);
    nx *= k;
    ny *= k;
  }
  const to12 = (n: number) => clamp(Math.round(2048 + n * 1792), 0, 4095);
  return [to12(nx), to12(ny)];
}

/** pc/convert.py `map_buttons`, with the same bits. */
function toSwitchButtons(buttons: number, hat: number, l2: number, r2: number, layout: "positional" | "label", threshold: number): [number, number, number] {
  const down = (b: PadButton) => (buttons & (1 << PS_BIT[b])) !== 0;
  const [Y, X, B, A, R, ZR] = [0x01, 0x02, 0x04, 0x08, 0x40, 0x80];
  const face: [PadButton, number][] =
    layout === "label" ? [["cross", A], ["circle", B], ["square", X], ["triangle", Y]] : [["cross", B], ["circle", A], ["square", Y], ["triangle", X]];
  let right = 0;
  let shared = 0;
  let left = 0;
  for (const [b, bit] of face) if (down(b)) right |= bit;
  if (down("r1")) right |= R;
  if (r2 >= threshold || down("r2")) right |= ZR;
  if (down("l1")) left |= 0x40;
  if (l2 >= threshold || down("l2")) left |= 0x80;
  if (down("create")) shared |= 0x01;
  if (down("options")) shared |= 0x02;
  if (down("r3")) shared |= 0x04;
  if (down("l3")) shared |= 0x08;
  if (down("ps")) shared |= 0x10;
  if (down("touchpad")) shared |= 0x20;
  const dirs = [[1, 0, 0, 0], [1, 1, 0, 0], [0, 1, 0, 0], [0, 1, 1, 0], [0, 0, 1, 0], [0, 0, 1, 1], [0, 0, 0, 1], [1, 0, 0, 1]][hat] ?? [0, 0, 0, 0];
  if (dirs[2]) left |= 0x01;
  if (dirs[0]) left |= 0x02;
  if (dirs[1]) left |= 0x04;
  if (dirs[3]) left |= 0x08;
  return [right, shared, left];
}

const hex = (bytes: number[]) => bytes.map((b) => (b & 0xff).toString(16).padStart(2, "0")).join("");

/** A fake DualSense report 0x01 (64 bytes), laid out as pc/parsers.py documents it. */
function rawReport(f: LiveFrame, seq: number, t: number): string {
  const r = new Array<number>(64).fill(0);
  const b = f.ps.buttons;
  const on = (name: PadButton) => ((b & (1 << PS_BIT[name])) !== 0 ? 1 : 0);
  r[0] = 0x01;
  r[1] = f.ps.lx; r[2] = f.ps.ly; r[3] = f.ps.rx; r[4] = f.ps.ry; r[5] = f.ps.l2; r[6] = f.ps.r2; r[7] = seq & 0xff;
  r[8] = f.ps.hat | (on("square") << 4) | (on("cross") << 5) | (on("circle") << 6) | (on("triangle") << 7);
  r[9] = on("l1") | (on("r1") << 1) | (on("l2") << 2) | (on("r2") << 3) | (on("create") << 4) | (on("options") << 5) | (on("l3") << 6) | (on("r3") << 7);
  r[10] = on("ps") | (on("touchpad") << 1);
  const s16 = (i: number, v: number) => {
    r[i] = v & 0xff;
    r[i + 1] = (v >> 8) & 0xff;
  };
  f.imu.gyro.forEach((v, i) => s16(16 + i * 2, v));
  f.imu.accel.forEach((v, i) => s16(22 + i * 2, v));
  const ts = Math.round((t * 1000) / 0.333) >>> 0;
  r[28] = ts & 0xff; r[29] = (ts >> 8) & 0xff; r[30] = (ts >> 16) & 0xff; r[31] = (ts >> 24) & 0xff;
  return hex(r);
}

// --- the backend -------------------------------------------------------------------------------------------------------

export interface MockOptions {
  /** Run on the real clock. Tests turn it off and call `advance`. */
  drive?: boolean;
  /** The scenario the world starts in (default: streaming). */
  scenario?: ScenarioName;
  /**
   * Seconds of running history to have behind the first page that listens: the latency seconds and the log lines of that
   * long ago are delivered to its first `latency` and `bridge-log` listener (`?warm=90`), so a panel opened for a screenshot
   * is not empty. Tests leave it at 0.
   */
  warm?: number;
  /** Occasional refused reports and their log lines, so the graphs and the log have something to show. The page turns it on. */
  noisy?: boolean;
}

type Handler = (payload: never) => void;

export class MockBackend {
  now = 0;
  settings: Settings = defaultSettings();
  world: World = baseWorld();
  running = false;
  stage: Stage = "off";
  sw: SwitchState = 0;
  leds = 0;
  pairing: BridgeState["pairing"] = { step: "idle", message: null };
  problem: BridgeState["link_problem"] = null;
  error: string | null = null;
  deviceFirmware: string | null = null;
  autostart = false;
  rawOpen = false;
  flashing: FlashRun | null = null;
  /** The latency seconds since the last reset, for "Copy summary". */
  seconds: LatencySecond[] = [];

  private tasks: Task[] = [];
  private listeners = new Map<string, Set<Handler>>();
  private lastState = "";
  private nextLive = 0;
  private nextLatency = 1000;
  private nextLog = 250;
  private logBuffer: LogLine[] = [];
  /** The log since the start, newest last (the real app keeps the last 500 lines in a ring). */
  private logHistory: LogLine[] = [];
  private replay = new Set<string>();
  private noisy = false;
  /** The last progress of the running flash: a page that connects mid-flash gets it first (the real one sends one every 100 ms). */
  private lastProgress: FlashProgress | null = null;
  private seq = 0;
  private rng = 0x2f6e2b1;
  private timer: ReturnType<typeof setInterval> | null = null;
  private lastReal = 0;
  private bridgeStartedAt = 0;
  /** Wall-clock time of virtual time 0, less the warm-up: the last warm second is "now" for the log. */
  private epoch = Date.now();

  constructor(options: MockOptions = {}) {
    this.noisy = options.noisy === true;
    const warm = Math.min(options.warm ?? 0, 600);
    this.epoch = Date.now() - warm * 1000;
    this.scenario(options.scenario ?? "streaming");
    if (warm > 0) {
      this.advance(warm * 1000);
      // the log history comes through `get_log`, as with the real backend; only the latency seconds are replayed
      this.replay = new Set(["latency"]);
    }
    if (options.drive !== false) this.drive();
  }

  // --- infrastructure ---

  /** A deterministic 0..1: the mock's noise is the same on every run. */
  private rand(): number {
    this.rng = (Math.imul(this.rng, 1664525) + 1013904223) >>> 0;
    return this.rng / 0x100000000;
  }

  private drive() {
    this.lastReal = Date.now();
    this.timer = setInterval(() => {
      const t = Date.now();
      // a throttled background tab must not replay minutes of frames at once
      this.advance(Math.min(t - this.lastReal, 500));
      this.lastReal = t;
    }, 16);
  }

  dispose() {
    if (this.timer) clearInterval(this.timer);
    this.timer = null;
    this.listeners.clear();
  }

  listen<T>(event: string, cb: (p: T) => void): () => void {
    let set = this.listeners.get(event);
    if (!set) this.listeners.set(event, (set = new Set()));
    set.add(cb as Handler);
    if (event === "flash-progress" && this.flashing && this.lastProgress) (cb as (p: unknown) => void)(this.lastProgress);
    if (this.replay.delete(event) && event === "latency") for (const s of this.seconds) (cb as (p: unknown) => void)(s);
    return () => void set.delete(cb as Handler);
  }

  private emit(event: string, payload: unknown) {
    for (const cb of this.listeners.get(event) ?? []) (cb as (p: unknown) => void)(payload);
  }

  private schedule(tag: Tag, ms: number, fn: () => void) {
    const task = { at: this.now + ms, tag, fn };
    let i = this.tasks.length;
    while (i > 0 && this.tasks[i - 1].at > task.at) i--;
    this.tasks.splice(i, 0, task);
  }

  private cancel(...tags: Tag[]) {
    this.tasks = this.tasks.filter((t) => !tags.includes(t.tag));
  }

  /** Runs everything that falls due in the next `ms` of virtual time, in order. */
  advance(ms: number) {
    const end = this.now + ms;
    for (;;) {
      const due = [this.tasks[0]?.at ?? Infinity, this.nextLive, this.nextLatency, this.nextLog];
      const next = Math.min(...due);
      if (next > end) break;
      this.now = next;
      if (this.tasks[0] && this.tasks[0].at === next) {
        this.tasks.shift()!.fn();
        continue;
      }
      if (next === this.nextLive) {
        this.nextLive += 1000 / 30;
        this.tickLive();
      } else if (next === this.nextLatency) {
        this.nextLatency += 1000;
        this.tickLatency();
      } else {
        this.nextLog += 250;
        this.flushLog();
      }
    }
    this.now = end;
  }

  private log(source: LogLine["source"], text: string) {
    this.logBuffer.push({ t: this.epoch + this.now, source, text });
  }

  private flushLog() {
    if (this.logBuffer.length === 0) return;
    const lines = this.logBuffer;
    this.logBuffer = [];
    this.logHistory.push(...lines);
    if (this.logHistory.length > 500) this.logHistory.splice(0, this.logHistory.length - 500);
    this.emit("bridge-log", lines);
  }

  // --- the state ---

  snapshot(): BridgeState {
    const w = this.world;
    const flashing = this.flashing !== null;
    const portOpen = this.stage === "link-open" || this.stage === "ready";
    const padOpen = this.running && w.pad !== null;
    const streaming = this.stage === "ready" && this.sw === 4 && padOpen;
    const phase: BridgeState["phase"] = !this.running
      ? "stopped"
      : flashing
        ? "flashing"
        : this.error
          ? "error"
          : this.stage === "ready"
            ? streaming ? "streaming" : "ready"
            : this.stage === "link-open" ? "link-open" : "searching";
    const status = this.stage === "ready" ? { state: this.sw, leds: this.leds } : null;
    const reported = (name: string) => this.settings.esp[name] ?? FIRMWARE_DEFAULT[name];
    return {
      running: this.running,
      phase,
      priority: this.running ? "mmcss-games-high" : null,
      controller: padOpen
        ? {
            name: w.pad!.name,
            vid: w.pad!.vid,
            pid: w.pad!.pid,
            layout: "dualsense",
            bus: w.pad!.bus,
            calibration: w.omega ? "nominal" : "device",
            rumble: !w.omega && this.settings.mapping.rumble,
          }
        : null,
      controller_hint: this.running ? w.hint : null,
      esp:
        this.running && portOpen && !flashing
          ? { port: PORT.name, chip: "ESP32", status, firmware: this.deviceFirmware, firmware_outdated: this.stage === "ready" && w.outdated }
          : null,
      link_problem: this.running && !flashing ? this.problem : null,
      pairing: this.pairing,
      config: SCHEMA.map((k) => ({
        key: k.name,
        desired: this.settings.esp[k.name] ?? null,
        reported: this.stage === "ready" ? reported(k.name) : null,
        reply: this.stage === "ready" && k.name in this.settings.esp ? "applied" : null,
      })),
      eff_gap_ms: this.stage === "ready" ? Math.max(reported("gap"), 4) : null,
      candidates: { pads: w.pad ? [w.pad] : [], ports: w.port === "none" ? [] : [PORT] },
      error: this.running ? this.error : null,
    };
  }

  /** Emits `bridge-state` when anything the page can see has changed. */
  private commit() {
    const s = this.snapshot();
    const key = JSON.stringify(s);
    if (key === this.lastState) return;
    this.lastState = key;
    this.emit("bridge-state", s);
  }

  // --- bridge life ---

  private begin(instant: boolean, holdAt: SwitchState | null = null) {
    const w = this.world;
    this.cancel("link");
    this.stage = "searching";
    this.sw = 0;
    this.leds = 0;
    this.problem = null;
    const step = (ms: number, fn: () => void) => (instant ? fn() : this.schedule("link", ms, fn));
    if (w.port === "none") return;
    if (w.port === "busy") {
      this.problem = { kind: "port-busy", message: "" };
      return;
    }
    step(500, () => {
      this.stage = "link-open";
      if (w.port === "no-firmware") {
        this.problem = { kind: "no-firmware-answer", message: `A USB-serial chip answers on ${PORT.name}, but no bridge firmware: flash it?` };
        this.log("app", `${PORT.name}: no STATUS within 10 s`);
        this.commit();
        return;
      }
      this.commit();
      step(500, () => {
        this.stage = "ready";
        this.sw = 0;
        this.log("esp32", `procon-bridge ${w.outdated ? "0.2.0" : FW_VERSION} boot, reset reason 1`);
        this.deviceFirmware = w.outdated ? "0.2.0" : FW_VERSION;
        this.commit();
        if (w.paired) this.reconnect(instant, holdAt);
      });
    });
  }

  /** Status 2, 3, 4: what the Switch does after a link comes up with a paired pad. */
  private reconnect(instant: boolean, holdAt: SwitchState | null) {
    const walk: [SwitchState, number][] = [[2, 1200], [3, 1200], [4, 1200]];
    const go = (i: number) => {
      const [state] = walk[i];
      this.sw = state;
      this.leds = state === 4 ? 0x01 : 0;
      this.commit();
      if (state === holdAt || i === walk.length - 1) return;
      const wait = walk[i + 1][1];
      if (instant) go(i + 1);
      else this.schedule("link", wait, () => go(i + 1));
    };
    go(0);
  }

  start() {
    if (this.running) return;
    this.running = true;
    this.error = null;
    this.bridgeStartedAt = this.now;
    this.logStart();
    this.begin(false);
    this.commit();
  }

  /** The first lines of a bridge start (docs/APP-DESIGN.md section 11): priority, timer, HID backend, port, controller. */
  private logStart() {
    this.log("app", "bridge: start");
    this.log("app", "priority: mmcss-games-high, timer 1 ms, power throttling off");
    this.log("app", "hid backend: hidapi 0.15 (windows)");
    this.log("app", this.world.port === "none" ? "port: none found" : `port: ${PORT.name} (${PORT.description})`);
    this.log("app", `controller: ${this.world.pad ? `${this.world.pad.name}, ${this.world.omega ? "nominal IMU scales, no rumble" : "IMU calibration from the controller"}` : "none"}`);
  }

  stop() {
    if (this.flashing) throw "A flash is running: wait for it to finish.";
    this.cancel("link", "pair");
    this.running = false;
    this.stage = "off";
    this.sw = 0;
    this.leds = 0;
    this.problem = null;
    this.error = null;
    this.pairing = { step: "idle", message: null };
    this.log("app", "bridge: stop");
    this.commit();
  }

  pair() {
    if (this.flashing) throw "A flash is running: wait for it to finish.";
    if (!this.running) this.start();
    this.cancel("pair");
    this.pairing = { step: "asking", message: null };
    this.commit();
    let waited = 0;
    const whenReady = () => {
      if (this.stage === "ready") return discoverable();
      waited += 200;
      if (waited > 10_000) {
        this.pairing = { step: "failed", message: "The ESP32 did not answer within 10 s." };
        this.commit();
        return;
      }
      this.schedule("pair", 200, whenReady);
    };
    const discoverable = () => {
      this.cancel("link");
      this.sw = 1;
      this.leds = 0;
      this.pairing = { step: "discoverable", message: null };
      this.log("esp32", "pairing: discoverable");
      this.commit();
      this.schedule("pair", 4000, () => {
        this.sw = 2;
        this.pairing = { step: "connecting", message: null };
        this.commit();
        this.schedule("pair", 1200, () => {
          this.sw = 3;
          this.commit();
          this.schedule("pair", 1200, () => {
            this.sw = 4;
            this.leds = 0x01;
            this.world.paired = true;
            this.pairing = { step: "done", message: null };
            this.log("esp32", "pairing: done, player LED 1");
            this.commit();
            this.schedule("pair", 3000, () => {
              this.pairing = { step: "idle", message: null };
              this.commit();
            });
          });
        });
      });
    };
    this.schedule("pair", 800, whenReady);
  }

  cancelPair() {
    this.cancel("pair");
    this.pairing = { step: "idle", message: null };
    if (this.sw === 1) this.sw = 0;
    this.log("app", "pairing: cancelled");
    this.commit();
  }

  // --- scenarios ---

  /** Puts the world and the bridge in one of the states of the design, at once (no walk through the steps before it). */
  scenario(name: ScenarioName) {
    this.cancel("link", "pair", "flash");
    this.flashing = null;
    this.world = baseWorld();
    this.pairing = { step: "idle", message: null };
    this.error = null;
    this.problem = null;
    this.running = true;
    this.bridgeStartedAt = this.now;
    let hold: SwitchState | null = null;
    switch (name) {
      case "stalled": this.world.stalled = true; break;
      case "omega": this.world.pad = OMEGA; this.world.omega = true; break;
      case "idle": this.world.paired = false; break;
      case "pairing": this.world.paired = false; break;
      case "connecting": hold = 2; break;
      case "handshake": hold = 3; break;
      case "stopped": this.running = false; break;
      case "no-esp": this.world.port = "none"; break;
      case "port-busy": this.world.port = "busy"; break;
      case "no-firmware": this.world.port = "no-firmware"; break;
      case "outdated": this.world.outdated = true; break;
      case "no-controller": this.world.pad = null; this.world.hint = PC_MODE_HINT; this.world.paired = false; break;
      case "error":
        this.error = "The controller thread stopped: HID read failed (device removed). Unplug and replug the receiver, then Retry.";
        this.world.paired = false;
        break;
    }
    this.stage = "off";
    this.sw = 0;
    this.leds = 0;
    if (this.running) {
      this.logStart();
      this.begin(true, hold);
      if (name === "pairing") {
        this.sw = 1;
        this.pairing = { step: "discoverable", message: null };
      }
      if (name === "flashing") void this.startFlash(false, true).catch(() => {});
    }
    this.seconds = [];
    this.commit();
  }

  // --- flashing ---

  private progress(p: FlashProgress) {
    this.lastProgress = p;
    this.emit("flash-progress", p);
  }

  /** `hold`: stop at 40 % of the app image (the "Flashing" scenario). */
  private startFlash(erase: boolean, hold = false): Promise<void> {
    if (this.world.port === "none") return Promise.reject("No ESP32 found to flash: plug in the board.");
    return new Promise<void>((resolve, reject) => {
      this.flashing = { erase, resolve, reject };
      this.cancel("link", "pair");
      this.stage = "off";
      this.pairing = { step: "idle", message: null };
      this.log("app", "flash: closing the port");
      this.commit();
      this.progress({ stage: "connecting", segment: null, done: 0, total: 0, message: null });
      if (this.world.flashFails) {
        this.schedule("flash", 1500, () => {
          const message = "Failed to connect to the ESP32 ROM bootloader. Hold BOOT, tap EN, release BOOT, then Retry.";
          this.progress({ stage: "error", segment: null, done: 0, total: 0, message });
          this.finishFlash(`flash: ${message}`, message);
        });
        return;
      }
      // done and total are bytes over the whole job, as firmware-flash reports them
      const grand = SEGMENT_BYTES.reduce((n, [, size]) => n + size, 0);
      let at = 1200;
      if (erase) {
        this.schedule("flash", at, () => this.progress({ stage: "erasing", segment: "nvs", done: 0, total: grand, message: null }));
        at += 800;
      }
      let written = 0;
      for (const [file, size] of SEGMENT_BYTES) {
        const chunks = Math.max(2, Math.ceil(size / 40_000));
        for (let i = 1; i <= chunks; i++) {
          const done = written + Math.round((size * i) / chunks);
          at += 100;
          this.schedule("flash", at, () => this.progress({ stage: "writing", segment: file, done, total: grand, message: null }));
          if (hold && file === "firmware.bin" && i / chunks >= 0.4) return;
        }
        written += size;
      }
      this.schedule("flash", at + 800, () => this.progress({ stage: "verifying", segment: null, done: grand, total: grand, message: null }));
      this.schedule("flash", at + 1600, () => this.progress({ stage: "resetting", segment: null, done: grand, total: grand, message: null }));
      this.schedule("flash", at + 2200, () => {
        this.progress({ stage: "done", segment: null, done: grand, total: grand, message: null });
        if (erase) {
          // the NVS is gone: the Switch is forgotten and the ESP32 settings are back to the firmware defaults
          this.world.paired = false;
          this.settings.esp = {};
        }
        this.deviceFirmware = FW_VERSION;
        this.world.outdated = false;
        if (this.world.port === "no-firmware") this.world.port = "ok";
        this.finishFlash(`flash: done, the board boots procon-bridge ${FW_VERSION}`, null);
      });
    });
  }

  private finishFlash(line: string, failure: string | null) {
    const run = this.flashing;
    this.flashing = null;
    this.lastProgress = null;
    this.log("app", line);
    if (this.running) this.begin(false);
    this.commit();
    if (failure) run?.reject(failure);
    else run?.resolve();
  }

  // --- tickers ---

  private tickLive() {
    if (!this.running || !this.world.pad) return;
    this.emit("live", this.frameAt(this.now));
  }

  frameAt(tms: number): LiveFrame {
    const s = tms / 1000;
    const w = this.world;
    const layout = this.settings.mapping.layout;
    const lx = byte(128 + 120 * Math.cos(s * 1.3));
    const ly = byte(128 + 120 * Math.sin(s * 1.3));
    const rx = byte(128 + 100 * Math.sin(s * 0.8));
    const ry = byte(128 + 80 * Math.sin(s * 1.6));
    const l2 = byte(Math.max(0, Math.sin(s * 0.9)) * 255);
    const r2 = byte(Math.max(0, Math.sin(s * 0.9 + 2.2)) * 255);
    const seg = Math.floor(s / 0.6) % 14;
    const hat = seg < 8 ? seg : 8;
    const slot = Math.floor(s / 0.45) % 24;
    let buttons = 0;
    if (slot < BUTTON_ORDER.length) buttons |= 1 << PS_BIT[BUTTON_ORDER[slot]];
    if (l2 >= 250) buttons |= 1 << PS_BIT.l2;
    if (r2 >= 250) buttons |= 1 << PS_BIT.r2;
    const gyro = w.stalled ? [0, 0, 0] : [40 * Math.sin(s * 1.1), 25 * Math.sin(s * 0.7 + 1), 60 * Math.sin(s * 0.5)].map((d) => Math.round(d * (13371 / 936)));
    const accel = [-688 + 300 * Math.sin(s * 0.5), 150 * Math.sin(s * 0.4 + 2), 4038 + 120 * Math.cos(s * 0.5)].map(Math.round);
    const frame: LiveFrame = {
      ps: { lx, ly, rx, ry, l2, r2, hat, buttons },
      sw: {
        buttons: toSwitchButtons(buttons, hat, l2, r2, layout, this.settings.mapping.trigger_threshold),
        ls: toSwitch(lx, ly),
        rs: toSwitch(rx, ry),
      },
      imu: { accel: accel as [number, number, number], gyro: gyro as [number, number, number] },
      stalled: w.stalled,
      pad_hz: 250,
      raw: null,
    };
    if (this.rawOpen) frame.raw = rawReport(frame, this.seq++, s);
    return frame;
  }

  private tickLatency() {
    if (!this.running || this.flashing) return;
    const w = this.world;
    const linked = this.stage === "ready";
    const j = () => this.rand() - 0.5;
    const t = Math.round((this.now - this.bridgeStartedAt) / 1000);
    const padRate = w.pad ? 250 + Math.round(j() * 3) : 0;
    const rtt = linked ? { mean: 1.2 + j() * 0.1, min: 1.05 + j() * 0.05, max: 1.6 + j() * 0.4 } : null;
    const pc = w.pad ? { mean: 0.03 + j() * 0.004, max: 0.09 + this.rand() * 0.07 } : null;
    // now and then the Bluetooth stack refuses a report or two: the graph has something to show
    const refused = this.noisy && linked && this.sw === 4 && this.rand() < 0.03 ? 1 + Math.floor(this.rand() * 3) : 0;
    if (refused > 0) this.log("esp32", `0x30 report refused by the stack (${refused} in the last second)`);
    const esp: EspStats | null = linked
      ? {
          accepted: 250 - refused,
          refused,
          inputs: padRate,
          wait_avg_us: 1400 + Math.round(j() * 300),
          wait_max_us: 3800 + Math.round(this.rand() * 900),
          enq_avg_us: 90 + Math.round(j() * 10),
          enq_max_us: 260,
          sniff_slots: this.settings.esp.sniff === 1 ? 18 : 0,
          gap_ms: this.settings.esp.gap ?? FIRMWARE_DEFAULT.gap,
          mode: this.settings.esp.mode ?? FIRMWARE_DEFAULT.mode,
          gyro: this.settings.esp.gyro ?? FIRMWARE_DEFAULT.gyro,
          allow_sniff: this.settings.esp.sniff ?? FIRMWARE_DEFAULT.sniff,
          eff_gap_ms: Math.max(this.settings.esp.gap ?? FIRMWARE_DEFAULT.gap, 4),
        }
      : null;
    const second: LatencySecond = {
      t,
      pad_rate: padRate,
      interval_ms: w.pad ? { mean: 4 + j() * 0.05, sd: 0.1 + this.rand() * 0.05, max: 4.6 + this.rand() * 1.5 } : null,
      pc_ms: pc,
      rtt_ms: rtt,
      esp,
      bad_writes: 0,
      keepalives: w.pad ? 0 : 125,
      est_ms: rtt && pc && esp ? rtt.mean / 2 + pc.mean + esp.wait_avg_us / 1000 + esp.enq_avg_us / 1000 + 0.54 : null,
    };
    this.seconds.push(second);
    if (this.seconds.length > 600) this.seconds.shift();
    this.emit("latency", second);
  }

  // --- commands ---

  private validate(s: Settings): Settings {
    const m = s.mapping;
    if (m.layout !== "positional" && m.layout !== "label") throw "The layout must be positional or label.";
    if (!(m.deadzone >= 0 && m.deadzone < 0.9)) throw "The deadzone must be at least 0 and below 0.9.";
    if (!Number.isInteger(m.trigger_threshold) || m.trigger_threshold < 0 || m.trigger_threshold > 255) throw "The trigger threshold must be a whole number from 0 to 255.";
    for (const [name, value] of Object.entries(s.esp)) {
      const def = SCHEMA.find((k) => k.name === name);
      if (!def) throw `${name} is not an ESP32 setting.`;
      if (!Number.isInteger(value) || value < def.min || value > def.max) throw `${def.label} must be a whole number from ${def.min} to ${def.max}.`;
    }
    return JSON.parse(JSON.stringify(s)) as Settings;
  }

  invoke(cmd: string, args: Record<string, unknown> = {}): Promise<unknown> {
    try {
      return Promise.resolve(this.run(cmd, args));
    } catch (e) {
      return Promise.reject(typeof e === "string" ? e : String(e));
    }
  }

  /** What the shell does when it saves settings: tell the page (`settings-changed`), whoever made the change. */
  private settingsChanged() {
    this.emit("settings-changed", JSON.parse(JSON.stringify(this.settings)));
  }

  /** The tray's "Pair with a Switch…": the page shows its confirmation (the real shell also shows the window first). */
  showPairing() {
    this.emit("show-pairing", null);
  }

  private run(cmd: string, args: Record<string, unknown>): unknown {
    switch (cmd) {
      case "get_state": return this.snapshot();
      case "start_bridge": this.settings.app.auto_start_bridge = true; this.settingsChanged(); return this.start();
      case "stop_bridge": this.settings.app.auto_start_bridge = false; this.settingsChanged(); return this.stop();
      case "pair": return this.pair();
      case "cancel_pair": return this.cancelPair();
      case "request_status": this.log("app", "COMMAND 0x02 sent"); return;
      case "get_settings": return JSON.parse(JSON.stringify(this.settings));
      case "set_settings": {
        const next = this.validate(args.settings as Settings);
        const before = this.settings.esp;
        // What only the shell changes (`select_port`, `select_pad`, the port the board answered on, the first-run flag)
        // stays as the shell has it, whatever copy the page held.
        next.devices.port = this.settings.devices.port;
        next.devices.pad = this.settings.devices.pad;
        next.devices.last_port = this.settings.devices.last_port;
        next.app.autostart_defaulted = this.settings.app.autostart_defaulted;
        this.settings = next;
        for (const [k, v] of Object.entries(next.esp)) {
          if (before[k] !== v) this.log("esp32", `cfg ${k}=${v}`);
        }
        this.commit();
        this.settingsChanged();
        return JSON.parse(JSON.stringify(next));
      }
      case "reset_esp_config":
        this.settings.esp = {};
        this.log("esp32", "cfg reset to defaults");
        this.commit();
        this.settingsChanged();
        return;
      case "get_config_schema": return SCHEMA;
      case "list_devices": return { pads: this.world.pad ? [this.world.pad] : [], ports: this.world.port === "none" ? [] : [PORT] };
      case "select_port": this.settings.devices.port = (args.id as string | null) ?? null; this.settingsChanged(); return;
      case "select_pad": this.settings.devices.pad = (args.id as string | null) ?? null; this.settingsChanged(); return;
      case "get_latency_summary": return this.summary();
      case "reset_latency": this.seconds = []; return;
      case "firmware_info": return { bundled: MANIFEST, device: this.deviceFirmware };
      case "pick_firmware": return "C:\\Users\\you\\procon\\firmware\\.pio\\build\\esp32dev";
      case "flash_firmware": {
        if (this.flashing) throw "A flash is already running.";
        return this.startFlash(args.erase_nvs === true);
      }
      case "get_autostart": return this.autostart;
      case "set_autostart": this.autostart = args.on === true; return;
      case "launched_at_startup": return false;
      case "open_logs_folder": this.log("app", "open_logs_folder"); return;
      case "get_log": return [...this.logHistory];
      case "set_raw_report": this.rawOpen = args.on === true; return;
      default: throw `Unknown command ${cmd}.`;
    }
  }

  /** The Python `format_summary` look, for "Copy summary". */
  private summary(): string[] {
    const s = this.seconds;
    if (s.length === 0) return ["no samples yet"];
    const avg = (f: (x: LatencySecond) => number | null) => {
      const v = s.map(f).filter((x): x is number => x !== null);
      return v.length ? (v.reduce((a, b) => a + b, 0) / v.length).toFixed(3) : "n/a";
    };
    return [
      `summary over ${s.length} s`,
      `pad rate  ${avg((x) => x.pad_rate)} /s`,
      `pc avg    ${avg((x) => x.pc_ms?.mean ?? null)} ms`,
      `rtt avg   ${avg((x) => x.rtt_ms?.mean ?? null)} ms`,
      `est       ${avg((x) => x.est_ms)} ms`,
    ];
  }
}

export const MOCK_WINDOW: WindowControls = {
  minimize: async () => {},
  toggleMaximize: async () => {},
  close: async () => {},
  isMaximized: async () => false,
  onResized: async () => () => {},
};

export function transportOf(mock: MockBackend): Transport {
  return {
    mock: true,
    invoke: <T>(cmd: string, args?: Record<string, unknown>) => mock.invoke(cmd, args) as Promise<T>,
    listen: async <T>(event: string, cb: (p: T) => void) => mock.listen<T>(event, cb),
    window: MOCK_WINDOW,
  };
}

/** The one the page uses: `?scenario=<name>` picks the world, the console gets `__mock`. */
export function createMockTransport(env?: PageEnv): Transport {
  const query = new URLSearchParams(env?.location?.search ?? "");
  const wanted = query.get("scenario");
  const scenario = SCENARIOS.find(([n]) => n === wanted)?.[0] ?? "streaming";
  const warm = Number(query.get("warm"));
  const mock = new MockBackend({ scenario, warm: Number.isFinite(warm) ? warm : 0, noisy: true });
  if (env) (env as unknown as { __mock?: MockBackend }).__mock = mock;
  return transportOf(mock);
}
