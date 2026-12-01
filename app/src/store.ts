import { create } from "zustand";
import {
  api,
  type BoardOption,
  type BridgeState,
  type ConfigKeyDef,
  type FirmwareInfo,
  type FlashProgress,
  type LatencySecond,
  type LiveFrame,
  type LogLine,
  type Settings,
} from "./api";
import { GROUPS, groupDef, type GroupId } from "./ui/settingsCatalog";
import { pushRing } from "./ui/ring";
import { validateSetting } from "./ui/settingsForm";
import { defaultTouchpad } from "./ui/touchForm";

/**
 * The page's state (docs/APP-DESIGN.md section 10.2). Rust owns the truth: `bridge` and `settings` are copies that its events
 * and answers replace. The high-rate data (`live` at 30 Hz, the latency seconds, the log) live in their own small stores, as
 * Better Cam keeps `useStats`, so only the components that draw them render again.
 */

export type Section = "live" | "latency" | "firmware" | "log";
export const SECTIONS: Section[] = ["live", "latency", "firmware", "log"];

export interface Ui {
  section: Section;
  rawOpen: boolean;
  graphSpan: 60 | 120;
  /** The settings drawer is open. Not saved: the window opens on the live view. */
  drawer: boolean;
  /** "Show advanced": the Advanced groups of the drawer. */
  advanced: boolean;
  /** The groups of the drawer the person opened (true) or closed (false); a group not in it is as `GROUPS` says. */
  groups: Partial<Record<GroupId, boolean>>;
  /** The controller drawing of the live view leans the way the pad is held (the turning arrows show either way). On by default. */
  tilt: boolean;
}

export const LATENCY_RING = 120;
export const LOG_RING = 500;
/** The wait before a settings edit goes to Rust, so a slider drag sends its end. */
export const SETTINGS_DEBOUNCE_MS = 250;

const STORAGE_KEY = "procon-bridge";

const DEFAULT_UI: Ui = { section: "live", rawOpen: false, graphSpan: 60, drawer: false, advanced: false, groups: {}, tilt: true };

/**
 * The UI-only preferences from `localStorage`: the section, the graph span, "Show advanced", the groups left open and the tilt. A corrupt or
 * missing entry gives the defaults, and so does a part of it that is not what it should be (a section of the old layout too).
 */
export function loadUi(): Ui {
  try {
    const s = JSON.parse(globalThis.localStorage?.getItem(STORAGE_KEY) ?? "") as Partial<Record<keyof Ui, unknown>>;
    const groups: Ui["groups"] = {};
    if (typeof s.groups === "object" && s.groups !== null) {
      for (const g of GROUPS) {
        const v = (s.groups as Record<string, unknown>)[g.id];
        if (typeof v === "boolean") groups[g.id] = v;
      }
    }
    return {
      section: SECTIONS.includes(s.section as Section) ? (s.section as Section) : DEFAULT_UI.section,
      rawOpen: false, // the expander is closed on every launch: the raw report costs Rust work
      graphSpan: s.graphSpan === 120 ? 120 : 60,
      drawer: false,
      advanced: s.advanced === true,
      groups,
      tilt: s.tilt !== false,
    };
  } catch {
    return { ...DEFAULT_UI, groups: {} };
  }
}

function saveUi(ui: Ui) {
  try {
    globalThis.localStorage?.setItem(STORAGE_KEY, JSON.stringify({ section: ui.section, graphSpan: ui.graphSpan, advanced: ui.advanced, groups: ui.groups, tilt: ui.tilt }));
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

// --- the stores ----------------------------------------------------------------------------------------------------

/**
 * The boards of the registry for the override list. A selector must return the same value for the same state: `s.firmware?.boards ?? []`
 * made a new array on every call while `firmware` was null, React saw the store change on every read and stopped with "Maximum update
 * depth exceeded". The empty list is one constant.
 */
export const NO_BOARDS: BoardOption[] = [];
export const selectBoards = (s: Pick<State, "firmware">): BoardOption[] => s.firmware?.boards ?? NO_BOARDS;

export const useLive = create<{ live: LiveFrame | null }>(() => ({ live: null }));
export const useLatency = create<{ seconds: LatencySecond[] }>(() => ({ seconds: [] }));
export const useLog = create<{ lines: LogLine[] }>(() => ({ lines: [] }));

export interface State {
  bridge: BridgeState | null;
  settings: Settings | null;
  schema: ConfigKeyDef[];
  /** The edits not yet sent: the changed values in the shape of `Settings`. */
  draft: Partial<Settings>;
  autostart: boolean;
  firmware: FirmwareInfo | null;
  flash: FlashProgress | null;
  ui: Ui;
  /** The dialog asks "forget the paired Switch?" before `pair` runs. */
  pairAsk: boolean;
  /** The group the last `openSettings(group)` asked for: the drawer scrolls to it and puts the focus on it (a new `seq` is a new ask, also when the drawer is already open). Not saved. */
  drawerTarget: { group: GroupId; seq: number } | null;
  error: string | null;
  notice: string | null;
  noticeSeq: number;

  init(): Promise<void>;
  askPair(open: boolean): void;
  /** The tray's "Pair with a Switch…": show the live view and ask "forget the paired Switch?" (nothing is paired before the answer). */
  showPairing(): void;
  start(): Promise<void>;
  stop(): Promise<void>;
  /** Stop, then start again: the "Retry" of a busy port or an error. */
  retry(): Promise<void>;
  pair(): Promise<void>;
  cancelPair(): Promise<void>;
  /** Checks the value (`validateSetting`), then keeps it and sends it after the debounce. Returns what is wrong with it, or null; a refused value changes nothing. */
  editSetting(path: string, value: unknown): string | null;
  /** Sends the draft now. True when nothing is left unsent: it went through, or there was nothing to send; false when Rust refused it (the message is the notice). */
  commitSettings(): Promise<boolean>;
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
  /**
   * "Reset all…" of the settings drawer: every mapping, touchpad, board, hardware and app setting back to its default (not the
   * Windows startup entry, which is the system's). One `set_settings`, then the board's own reset and the three selections. It stops at
   * the first step that fails and says which one; "back to their defaults" is only said when every step went through.
   */
  resetAll(): Promise<void>;
  setSection(s: Section): void;
  setDrawer(open: boolean): void;
  /** Opens the drawer, on a group when given: an Advanced group turns "Show advanced" on, the group opens, and the drawer scrolls to it (`drawerTarget`). */
  openSettings(group?: GroupId): void;
  setAdvanced(on: boolean): void;
  setGroupOpen(id: GroupId, open: boolean): void;
  setRawOpen(open: boolean): void;
  setGraphSpan(span: 60 | 120): void;
  setTilt(on: boolean): void;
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
let targetSeq = 0;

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

  /**
   * Sends the draft now. Rejects with Rust's sentence when it refuses it; the page's copy then goes back to what Rust has, so a refused
   * value does not stay on screen as if it were saved.
   */
  const sendDraft = async (): Promise<void> => {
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
      const truth = await api.getSettings().catch(() => null);
      if (truth) set({ settings: truth, draft: {} });
      throw e;
    }
  };

  return {
    bridge: null,
    settings: null,
    schema: [],
    draft: {},
    autostart: false,
    firmware: null,
    flash: null,
    ui: loadUi(),
    pairAsk: false,
    drawerTarget: null,
    error: null,
    notice: null,
    noticeSeq: 0,

    askPair: (pairAsk) => set({ pairAsk }),

    showPairing: () => {
      const { bridge } = get();
      if (bridge?.phase === "flashing") return say("The firmware is being flashed: pair when it is done.");
      setUi({ section: "live" });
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
      if (!s.settings) return null;
      const why = validateSetting(path, value, s.schema);
      if (why) return why;
      // a drag edits one path many times: only its last value is worth keeping
      const last = pendingEdits[pendingEdits.length - 1];
      if (last && last[0] === path) last[1] = value;
      else pendingEdits.push([path, value]);
      set({ settings: setPath(s.settings, path, value), draft: setPath(s.draft as object, path, value) as Partial<Settings> });
      if (settingsTimer !== undefined) clearTimeout(settingsTimer);
      settingsTimer = setTimeout(() => void get().commitSettings(), SETTINGS_DEBOUNCE_MS);
      return null;
    },

    commitSettings: async () => {
      try {
        await sendDraft();
        return true;
      } catch (e) {
        say(sentence(e));
        return false;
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

    resetAll: async () => {
      if (!get().settings) return;
      // the settings in one send: mapping, touchpad, the override fields, the app preferences
      const edits: [string, unknown][] = [
        ["mapping.layout", "positional"],
        ["mapping.deadzone", 0],
        ["mapping.trigger_threshold", 30],
        ["mapping.rumble", true],
        ["mapping.touchpad", defaultTouchpad()],
        ["devices.vidpid", null],
        ["devices.format", null],
        ["app.auto_start_bridge", true],
        ["app.close_to_tray", true],
        ["app.measure_in_background", false],
      ];
      // then the board's keys, and the three choices that are commands (they save through the shell)
      const steps: [string, () => Promise<unknown>][] = [
        [
          "the app settings",
          async () => {
            for (const [path, value] of edits) {
              const why = get().editSetting(path, value);
              if (why) throw why;
            }
            await sendDraft();
          },
        ],
        ["the board's own settings", () => api.resetEspConfig()],
        ["the port choice", () => api.selectPort(null)],
        ["the controller choice", () => api.selectPad(null)],
        ["the board type", () => api.selectBoard(null)],
      ];
      let failed: string | null = null;
      for (const [what, step] of steps) {
        try {
          await step();
        } catch (e) {
          failed = `Reset stopped: ${what} could not be reset (${sentence(e)}). The steps after it were not run.`;
          break;
        }
      }
      // what Rust has now, whether it went all the way or stopped half way
      const settings = await api.getSettings().catch(() => null);
      if (settings) set({ settings: withPendingEdits(settings) });
      say(failed ?? "All settings are back to their defaults.");
    },

    setSection: (section) => setUi({ section }),
    setDrawer: (drawer) => {
      set({ drawerTarget: null });
      setUi({ drawer });
    },
    openSettings: (group) => {
      const patch: Partial<Ui> = { drawer: true };
      if (group) {
        if (groupDef(group).advanced) patch.advanced = true;
        patch.groups = { ...get().ui.groups, [group]: true };
      }
      // a new object for every ask, so the drawer reacts to a second ask for the same group; no group asks for nothing
      set({ drawerTarget: group ? { group, seq: ++targetSeq } : null });
      setUi(patch);
    },
    setAdvanced: (advanced) => setUi({ advanced }),
    setGroupOpen: (id, open) => setUi({ groups: { ...get().ui.groups, [id]: open } }),
    setRawOpen: (rawOpen) => {
      setUi({ rawOpen });
      void api.setRawReport(rawOpen).catch(() => {});
    },
    setGraphSpan: (graphSpan) => setUi({ graphSpan }),
    setTilt: (tilt) => setUi({ tilt }),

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
