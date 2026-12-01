import { create } from "zustand";
import {
  api,
  type BridgeState,
  type ConfigKeyDef,
  type FirmwareInfo,
  type FlashProgress,
  type LatencySecond,
  type LiveFrame,
  type LogLine,
  type Settings,
} from "./api";
import { pushRing } from "./ui/ring";
import { validateTouchSetting } from "./ui/touchForm";

/**
 * The page's state (docs/APP-DESIGN.md section 10.2). Rust owns the truth: `bridge` and `settings` are copies that its events
 * and answers replace. The high-rate data (`live` at 30 Hz, the latency seconds, the log) live in their own small stores, as
 * Better Cam keeps `useStats`, so only the components that draw them render again.
 */

export type Section = "overview" | "latency" | "settings" | "firmware" | "log";
export const SECTIONS: Section[] = ["overview", "latency", "settings", "firmware", "log"];

export interface Ui {
  section: Section;
  rawOpen: boolean;
  graphSpan: 60 | 120;
}

export const LATENCY_RING = 120;
export const LOG_RING = 500;
/** The wait before a settings edit goes to Rust, so a slider drag sends its end. */
export const SETTINGS_DEBOUNCE_MS = 250;

const STORAGE_KEY = "procon-bridge";

const DEFAULT_UI: Ui = { section: "overview", rawOpen: false, graphSpan: 60 };

/** The UI-only preferences from `localStorage`: the section and the graph span. A corrupt or missing entry gives the defaults. */
export function loadUi(): Ui {
  try {
    const s = JSON.parse(globalThis.localStorage?.getItem(STORAGE_KEY) ?? "") as Partial<Ui>;
    return {
      section: SECTIONS.includes(s.section as Section) ? (s.section as Section) : DEFAULT_UI.section,
      rawOpen: false, // the expander is closed on every launch: the raw report costs Rust work
      graphSpan: s.graphSpan === 120 ? 120 : 60,
    };
  } catch {
    return { ...DEFAULT_UI };
  }
}

function saveUi(ui: Ui) {
  try {
    globalThis.localStorage?.setItem(STORAGE_KEY, JSON.stringify({ section: ui.section, graphSpan: ui.graphSpan }));
  } catch {
    // a full or blocked storage only loses the preference
  }
}

// --- settings edits ------------------------------------------------------------------------------------------------

/** A copy of `obj` with the value at a dotted path (`mapping.deadzone`, `esp.gap`) set; `undefined` removes the key. */
export function setPath<T extends object>(obj: T, path: string, value: unknown): T {
  const keys = path.split(".");
  const copy = (o: unknown, i: number): unknown => {
    const base = { ...((o as Record<string, unknown>) ?? {}) };
    if (i === keys.length - 1) {
      if (value === undefined) delete base[keys[i]];
      else base[keys[i]] = value;
    } else {
      base[keys[i]] = copy(base[keys[i]], i + 1);
    }
    return base;
  };
  return copy(obj, 0) as T;
}

export type SettingsValidator = (path: string, value: unknown, schema: ConfigKeyDef[]) => string | null;

const isInt = (v: unknown): v is number => typeof v === "number" && Number.isInteger(v);

/**
 * The checks the store makes before anything is sent (Rust checks again and its answer wins): the fixed mapping ranges and
 * the ESP32 ranges from the schema. WP7's `ui/settingsForm.ts` may replace it with `setSettingsValidator`.
 */
export const basicValidator: SettingsValidator = (path, value, schema) => {
  if (path === "mapping.deadzone") return typeof value === "number" && value >= 0 && value < 0.9 ? null : "The deadzone must be at least 0 and below 0.9.";
  if (path === "mapping.trigger_threshold") return isInt(value) && value >= 0 && value <= 255 ? null : "The trigger threshold must be a whole number from 0 to 255.";
  if (path === "mapping.layout") return value === "positional" || value === "label" ? null : "The layout must be positional or label.";
  if (path === "mapping.touchpad" || path.startsWith("mapping.touchpad.")) return validateTouchSetting(path, value);
  if (path.startsWith("esp.")) {
    const def = schema.find((k) => k.name === path.slice(4));
    if (!def) return `${path.slice(4)} is not an ESP32 setting.`;
    if (value === undefined) return null; // back to the firmware default
    return isInt(value) && value >= def.min && value <= def.max ? null : `${def.label} must be a whole number from ${def.min} to ${def.max}.`;
  }
  return null;
};

let validator: SettingsValidator = basicValidator;
export function setSettingsValidator(v: SettingsValidator): void {
  validator = v;
}

// --- the stores ----------------------------------------------------------------------------------------------------

export const useLive = create<{ live: LiveFrame | null }>(() => ({ live: null }));
export const useLatency = create<{ seconds: LatencySecond[] }>(() => ({ seconds: [] }));
export const useLog = create<{ lines: LogLine[] }>(() => ({ lines: [] }));

export interface State {
  bridge: BridgeState | null;
  settings: Settings | null;
  schema: ConfigKeyDef[];
  /** The edits not yet sent: the changed values in the shape of `Settings`. */
  draft: Partial<Settings>;
  /** Path of a field (`mapping.deadzone`) to what is wrong with its value. */
  fieldErrors: Record<string, string>;
  autostart: boolean;
  firmware: FirmwareInfo | null;
  flash: FlashProgress | null;
  ui: Ui;
  /** The Switch card asks "forget the paired Switch?" before `pair` runs. */
  pairAsk: boolean;
  error: string | null;
  notice: string | null;
  noticeSeq: number;

  init(): Promise<void>;
  askPair(open: boolean): void;
  /** The tray's "Pair with a Switch…": show the Overview and ask "forget the paired Switch?" (nothing is paired before the answer). */
  showPairing(): void;
  start(): Promise<void>;
  stop(): Promise<void>;
  /** Stop, then start again: the "Retry" of a busy port or an error. */
  retry(): Promise<void>;
  pair(): Promise<void>;
  cancelPair(): Promise<void>;
  editSetting(path: string, value: unknown): void;
  /** Sends the draft now. */
  commitSettings(): Promise<void>;
  resetEspKey(name: string): void;
  resetEsp(): Promise<void>;
  selectPort(id: string | null): Promise<void>;
  selectPad(id: string | null): Promise<void>;
  /** The board override; `null` = the app decides. */
  selectBoard(id: string | null): Promise<void>;
  /** "Detect board": reads the chip with espflash (the ESP32 restarts once). The result is `bridge.detect`. */
  detectBoard(): Promise<void>;
  flashBundled(eraseNvs: boolean): Promise<void>;
  flashFile(eraseNvs: boolean): Promise<void>;
  setAutostart(on: boolean): Promise<void>;
  setSection(s: Section): void;
  setRawOpen(open: boolean): void;
  setGraphSpan(span: 60 | 120): void;
  resetLatency(): Promise<void>;
  copySummary(): Promise<void>;
  openLogs(): Promise<void>;
  say(notice: string): void;
  dismissNotice(): void;
  dismissError(): void;
}

const sentence = (e: unknown): string => (typeof e === "string" ? e : e instanceof Error ? e.message : String(e));

let unlisten: (() => void)[] = [];
let initPromise: Promise<void> | null = null;
let settingsTimer: ReturnType<typeof setTimeout> | undefined;
/**
 * The edits not yet sent, in order, as (dotted path, value); `undefined` removes the key. `draft` has the same edits in the shape of
 * `Settings` but cannot say "removed", and a copy of Rust's settings that arrives meanwhile (`settings-changed`) must not undo them.
 */
let pendingEdits: [string, unknown][] = [];

/** Rust's settings with the edits not yet sent put back on top. */
function withPendingEdits(settings: Settings): Settings {
  return pendingEdits.reduce((s, [path, value]) => setPath(s, path, value), settings);
}

// The log: `get_log` (the ring Rust keeps) is read after the listener is set. Batches that arrive while it is on its way wait in
// `logGate`; lines Rust had put in the ring but not yet sent as an event are in the snapshot and come again as an event, so
// `logSeen` counts the snapshot's lines by key and drops that many matching lines from the events.
const logKey = (l: LogLine): string => `${l.t}|${l.source}|${l.text}`;
let logGate: LogLine[][] | null = null;
let logSeen = new Map<string, number>();

function appendLog(lines: LogLine[]): void {
  const fresh = lines.filter((l) => {
    const k = logKey(l);
    const n = logSeen.get(k) ?? 0;
    if (n === 0) return true;
    if (n === 1) logSeen.delete(k);
    else logSeen.set(k, n - 1);
    return false;
  });
  if (fresh.length > 0) useLog.setState((s) => ({ lines: pushRing(s.lines, fresh, LOG_RING) }));
}

function onLogBatch(lines: LogLine[]): void {
  if (logGate) logGate.push(lines);
  else appendLog(lines);
}

/** Puts the snapshot first, then the batches that came meanwhile. */
function releaseLog(snapshot: LogLine[]): void {
  logSeen = new Map();
  for (const l of snapshot) logSeen.set(logKey(l), (logSeen.get(logKey(l)) ?? 0) + 1);
  if (snapshot.length > 0) useLog.setState((s) => ({ lines: pushRing(s.lines, snapshot, LOG_RING) }));
  const gate = logGate ?? [];
  logGate = null;
  for (const batch of gate) appendLog(batch);
}

/** Drops the event listeners and the pending settings timer, so a test (or a hot reload) can start over. */
export function teardown(): void {
  for (const off of unlisten) off();
  unlisten = [];
  logGate = null;
  logSeen = new Map();
  initPromise = null;
  pendingEdits = [];
  if (settingsTimer !== undefined) clearTimeout(settingsTimer);
  settingsTimer = undefined;
}

export const useStore = create<State>((set, get) => {
  const say = (notice: string) => set((s) => ({ notice, noticeSeq: s.noticeSeq + 1 }));
  /** Runs a command; a refusal becomes a toast with Rust's sentence. */
  const run = async (what: () => Promise<unknown>): Promise<boolean> => {
    try {
      await what();
      return true;
    } catch (e) {
      say(sentence(e));
      return false;
    }
  };
  const setUi = (patch: Partial<Ui>) =>
    set((s) => {
      const ui = { ...s.ui, ...patch };
      saveUi(ui);
      return { ui };
    });

  const flashWith = async (source: "bundled" | { path: string }, eraseNvs: boolean) => {
    // the first progress event comes from Rust; until then the panel already shows the job
    set({ flash: { stage: "connecting", segment: null, done: 0, total: 0, message: null } });
    try {
      await api.flashFirmware(source, eraseNvs);
      void api.firmwareInfo().then((firmware) => set({ firmware }), () => {});
    } catch (e) {
      const message = sentence(e);
      set({ flash: { stage: "error", segment: null, done: 0, total: 0, message } });
      say(message);
    }
  };

  return {
    bridge: null,
    settings: null,
    schema: [],
    draft: {},
    fieldErrors: {},
    autostart: false,
    firmware: null,
    flash: null,
    ui: loadUi(),
    pairAsk: false,
    error: null,
    notice: null,
    noticeSeq: 0,

    askPair: (pairAsk) => set({ pairAsk }),

    showPairing: () => {
      const { bridge } = get();
      if (bridge?.phase === "flashing") return say("The firmware is being flashed: pair when it is done.");
      setUi({ section: "overview" });
      // a pairing that is already running is shown, not asked again: asking would forget the Switch a second time
      const pairing = bridge?.pairing.step === "asking" || bridge?.pairing.step === "discoverable" || bridge?.esp?.status?.state === 1;
      set({ pairAsk: !pairing });
    },

    init: () => {
      if (initPromise) return initPromise;
      initPromise = (async () => {
        // The events first, so a change between the events and the reads below is not lost.
        logGate = [];
        unlisten = await Promise.all([
          api.onBridgeState((bridge) => {
            set({ bridge });
            // no pad (or stopped): the live view has nothing to draw
            if (!bridge.running || !bridge.controller) useLive.setState({ live: null });
          }),
          api.onLive((live) => useLive.setState({ live })),
          api.onLatency((l) => useLatency.setState((s) => ({ seconds: pushRing(s.seconds, [l], LATENCY_RING) }))),
          api.onBridgeLog(onLogBatch),
          api.onFlashProgress((flash) => {
            set({ flash });
            if (flash.stage === "done") void api.firmwareInfo().then((firmware) => set({ firmware }), () => {});
          }),
          // Rust saves settings by itself too (Start and Stop, the port the board answered on): keep the page's copy current, or the
          // next edit sends the old value back (a Stop undone by "auto_start_bridge: true")
          api.onSettingsChanged((settings) => set({ settings: withPendingEdits(settings) })),
          api.onShowPairing(() => get().showPairing()),
        ]);
        // A page opened late still shows what the bridge logged before it: the snapshot, then the events.
        releaseLog(await api.getLog().catch(() => []));
        const [bridge, settings, schema, autostart, firmware] = await Promise.allSettled([
          api.getState(),
          api.getSettings(),
          api.getConfigSchema(),
          api.getAutostart(),
          api.firmwareInfo(),
        ]);
        set((s) => ({
          bridge: bridge.status === "fulfilled" ? bridge.value : s.bridge,
          settings: settings.status === "fulfilled" ? settings.value : s.settings,
          schema: schema.status === "fulfilled" ? schema.value : s.schema,
          autostart: autostart.status === "fulfilled" ? autostart.value : s.autostart,
          firmware: firmware.status === "fulfilled" ? firmware.value : s.firmware,
        }));
        if (bridge.status === "rejected" || settings.status === "rejected") {
          set({ error: `The app could not read the bridge: ${sentence((bridge.status === "rejected" ? bridge : (settings as PromiseRejectedResult)).reason)}` });
        }
        if (get().ui.rawOpen) void api.setRawReport(true).catch(() => {});
      })();
      return initPromise;
    },

    start: async () => void (await run(api.startBridge)),
    stop: async () => void (await run(api.stopBridge)),
    retry: async () => {
      if (await run(api.stopBridge)) await run(api.startBridge);
    },
    pair: async () => {
      set({ pairAsk: false });
      await run(api.pair);
    },
    cancelPair: async () => void (await run(api.cancelPair)),

    editSetting: (path, value) => {
      const s = get();
      if (!s.settings) return;
      const why = validator(path, value, s.schema);
      if (why) {
        set({ fieldErrors: { ...s.fieldErrors, [path]: why } });
        return;
      }
      const { [path]: _gone, ...errors } = s.fieldErrors;
      // a drag edits one path many times: only its last value is worth keeping
      const last = pendingEdits[pendingEdits.length - 1];
      if (last && last[0] === path) last[1] = value;
      else pendingEdits.push([path, value]);
      set({ settings: setPath(s.settings, path, value), draft: setPath(s.draft as object, path, value) as Partial<Settings>, fieldErrors: errors });
      if (settingsTimer !== undefined) clearTimeout(settingsTimer);
      settingsTimer = setTimeout(() => void get().commitSettings(), SETTINGS_DEBOUNCE_MS);
    },

    commitSettings: async () => {
      if (settingsTimer !== undefined) clearTimeout(settingsTimer);
      settingsTimer = undefined;
      const { settings, draft } = get();
      if (!settings || Object.keys(draft).length === 0) return;
      pendingEdits = [];
      set({ draft: {} });
      try {
        // Rust validates again; what it answers is what is stored and applied
        const saved = await api.setSettings(settings);
        // an edit that arrived while this one was on its way keeps its own copy
        if (Object.keys(get().draft).length === 0) set({ settings: saved });
      } catch (e) {
        say(sentence(e));
        const truth = await api.getSettings().catch(() => null);
        if (truth) set({ settings: truth, draft: {} });
      }
    },

    resetEspKey: (name) => get().editSetting(`esp.${name}`, undefined),

    resetEsp: async () => {
      if (!(await run(api.resetEspConfig))) return;
      const settings = await api.getSettings().catch(() => null);
      if (settings) set({ settings });
    },

    selectPort: async (id) => {
      if (await run(() => api.selectPort(id))) set({ settings: await api.getSettings().catch(() => get().settings) });
    },
    selectPad: async (id) => {
      if (await run(() => api.selectPad(id))) set({ settings: await api.getSettings().catch(() => get().settings) });
    },
    selectBoard: async (id) => {
      if (await run(() => api.selectBoard(id))) set({ settings: await api.getSettings().catch(() => get().settings) });
    },
    detectBoard: async () => void (await run(api.detectBoard)),

    flashBundled: (eraseNvs) => flashWith("bundled", eraseNvs),
    flashFile: async (eraseNvs) => {
      let path: string | null = null;
      if (!(await run(async () => void (path = await api.pickFirmware())))) return;
      if (path) await flashWith({ path }, eraseNvs);
    },

    setAutostart: async (on) => {
      if (await run(() => api.setAutostart(on))) set({ autostart: await api.getAutostart().catch(() => on) });
    },

    setSection: (section) => setUi({ section }),
    setRawOpen: (rawOpen) => {
      setUi({ rawOpen });
      void api.setRawReport(rawOpen).catch(() => {});
    },
    setGraphSpan: (graphSpan) => setUi({ graphSpan }),

    resetLatency: async () => {
      if (await run(api.resetLatency)) useLatency.setState({ seconds: [] });
    },
    copySummary: async () => {
      try {
        const text = (await api.getLatencySummary()).join("\n");
        await globalThis.navigator.clipboard.writeText(text);
        say("Latency summary copied.");
      } catch (e) {
        say(`Could not copy the summary: ${sentence(e)}`);
      }
    },
    openLogs: async () => void (await run(api.openLogsFolder)),

    say,
    dismissNotice: () => set({ notice: null }),
    dismissError: () => set({ error: null }),
  };
});
