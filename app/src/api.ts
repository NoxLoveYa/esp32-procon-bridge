import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";

/**
 * Everything the page knows about the backend: payload types (snake_case, as Rust serialises them, docs/APP-DESIGN.md
 * section 9.3) and one `api` object of typed wrappers over the Tauri commands and events (sections 9.1 and 9.2).
 *
 * The page has two backends behind the same `Transport`: Tauri, and the fake one in `mock.ts` (no Tauri around, or `?mock`
 * in the address). Nothing outside this file knows which one runs.
 */

export type Phase = "stopped" | "searching" | "link-open" | "ready" | "streaming" | "flashing" | "error";
/** STATUS byte 0: idle, pairing, connecting, handshake, streaming. */
export type SwitchState = 0 | 1 | 2 | 3 | 4;
export type PadLayout = "dualsense" | "ds4";
export type Bus = "usb" | "bluetooth";

export interface PadInfo {
  /** The HID path: what `select_pad` takes. */
  path: string;
  name: string;
  vid: number;
  pid: number;
  bus: Bus;
}

export interface PortInfo {
  /** `COM5`: what `select_port` takes. */
  name: string;
  vid: number | null;
  pid: number | null;
  description: string;
  serial: string | null;
}

export interface BridgeState {
  running: boolean;
  phase: Phase;
  priority: "mmcss-games-high" | "time-critical" | "normal" | null;
  controller: {
    name: string;
    vid: number;
    pid: number;
    layout: PadLayout;
    bus: Bus;
    calibration: "device" | "nominal";
    rumble: boolean;
  } | null;
  /** e.g. the Omega receiver in PC mode, a pad hidden by HidHide. */
  controller_hint: string | null;
  esp: {
    port: string;
    chip: string;
    status: { state: SwitchState; leds: number } | null;
    firmware: string | null;
    firmware_outdated: boolean;
  } | null;
  link_problem: { kind: "port-busy" | "no-firmware-answer" | "write-fails" | "lost"; message: string } | null;
  pairing: { step: "idle" | "asking" | "discoverable" | "connecting" | "done" | "failed"; message: string | null };
  config: { key: string; desired: number | null; reported: number | null; reply: "applied" | "rejected" | "no-reply" | null }[];
  eff_gap_ms: number | null;
  candidates: { pads: PadInfo[]; ports: PortInfo[] };
  error: string | null;
}

/**
 * `ps.buttons` bits, in the order of `PadState` (pc/parsers.py), see `ui/pad.ts` for the names. The d-pad is `ps.hat`
 * (0 = north, clockwise, 8 = neutral); the analog triggers are `ps.l2` and `ps.r2` (0..255), the digital click is a bit.
 */
export interface LiveFrame {
  ps: { lx: number; ly: number; rx: number; ry: number; l2: number; r2: number; hat: number; buttons: number };
  /** The Switch values sent: the three button bytes (right, shared, left) and the 12-bit sticks (centre 2048). */
  sw: { buttons: [number, number, number]; ls: [number, number]; rs: [number, number] };
  /** The newest sample in Switch units: accel in 1/4096 G, gyro in 1/14.2842 deg/s. */
  imu: { accel: [number, number, number]; gyro: [number, number, number] };
  stalled: boolean;
  pad_hz: number;
  /** Hex of the last report, only while "Raw report" is open (`set_raw_report`). */
  raw: string | null;
}

export interface EspStats {
  accepted: number;
  refused: number;
  inputs: number;
  wait_avg_us: number;
  wait_max_us: number;
  enq_avg_us: number;
  enq_max_us: number;
  sniff_slots: number;
  gap_ms: number;
  mode: number;
  gyro: number;
  allow_sniff: number;
  eff_gap_ms: number;
}

export interface LatencySecond {
  t: number;
  pad_rate: number;
  interval_ms: { mean: number; sd: number; max: number } | null;
  pc_ms: { mean: number; max: number } | null;
  rtt_ms: { mean: number; min: number; max: number } | null;
  esp: EspStats | null;
  bad_writes: number;
  keepalives: number;
  est_ms: number | null;
}

export interface LogLine {
  t: number;
  source: "esp32" | "app";
  text: string;
}

export interface FlashProgress {
  stage: "connecting" | "erasing" | "writing" | "verifying" | "resetting" | "done" | "error";
  segment: string | null;
  done: number;
  total: number;
  message: string | null;
}

/** `procon-protocol::config::ConfigKeyDef`, from `get_config_schema`. */
export interface ConfigKeyDef {
  id: number;
  name: string;
  min: number;
  max: number;
  label: string;
  help: string;
  /** Empty = a number between `min` and `max`. */
  options: [number, string][];
  applies: "immediately" | "next-connection" | "immediately-if-possible";
}

export interface Settings {
  version: number;
  mapping: { layout: "positional" | "label"; deadzone: number; trigger_threshold: number; rumble: boolean };
  /** ESP32 key name to value; a missing key means "the firmware's own default". */
  esp: Record<string, number>;
  devices: {
    port: string | null;
    pad: string | null;
    vidpid: [number, number] | null;
    format: PadLayout | null;
    last_port: { name: string; vid: number | null; pid: number | null; serial: string | null } | null;
  };
  app: { auto_start_bridge: boolean; close_to_tray: boolean; measure_in_background: boolean; autostart_defaulted: boolean };
}

export interface FirmwareManifest {
  version: string;
  git: string;
  chip: string;
  flash_size: string;
  segments: { file: string; offset: number; sha256: string }[];
}

export type FlashSource = "bundled" | { path: string };

/** The window buttons of the custom title bar. The fake backend has no window: its versions do nothing. */
export interface WindowControls {
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  close(): Promise<void>;
  isMaximized(): Promise<boolean>;
  /** Calls back when the window is resized; resolves to the unsubscribe function. */
  onResized(cb: () => void): Promise<() => void>;
}

export interface Transport {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
  listen<T>(event: string, cb: (payload: T) => void): Promise<() => void>;
  window: WindowControls;
  /** Set by the fake backend. */
  mock?: boolean;
}

/** What `pickMock` reads of the page, so a test can pass its own. */
export interface PageEnv {
  location?: { search: string };
  __TAURI_INTERNALS__?: unknown;
  __TAURI__?: unknown;
}

/**
 * The fake backend runs when the page is not inside Tauri (no `__TAURI_INTERNALS__`, which Tauri 2 always injects, nor
 * `__TAURI__`, which only exists with `withGlobalTauri`) or when the address has `?mock`.
 */
export function pickMock(env: PageEnv | undefined): boolean {
  if (!env) return true;
  const forced = /[?&]mock(=|&|$)/.test(env.location?.search ?? "");
  return forced || (env.__TAURI_INTERNALS__ === undefined && env.__TAURI__ === undefined);
}

function tauriTransport(): Transport {
  // The window API reads Tauri's internals when it is called, never at import time: the fake page has none.
  const win = async () => (await import("@tauri-apps/api/window")).getCurrentWindow();
  return {
    invoke: (cmd, args) => tauriInvoke(cmd, args),
    listen: async (event, cb) => tauriListen(event, (e) => cb(e.payload as never)),
    window: {
      minimize: async () => (await win()).minimize(),
      toggleMaximize: async () => (await win()).toggleMaximize(),
      close: async () => (await win()).close(),
      isMaximized: async () => (await win()).isMaximized(),
      onResized: async (cb) => (await win()).onResized(() => cb()),
    },
  };
}

let current: Promise<Transport> | null = null;

function transport(): Promise<Transport> {
  if (!current) {
    const env = typeof window === "undefined" ? undefined : (window as unknown as PageEnv);
    current = pickMock(env) ? import("./mock").then((m) => m.createMockTransport(env)) : Promise.resolve(tauriTransport());
  }
  return current;
}

/** Tests and the mock panel swap the backend. */
export function useTransport(t: Transport | Promise<Transport>): void {
  current = Promise.resolve(t);
}

/** True when the page runs against the fake backend. */
export const isMock = async (): Promise<boolean> => (await transport()).mock === true;

const call = async <T>(cmd: string, args?: Record<string, unknown>): Promise<T> => (await transport()).invoke<T>(cmd, args);
const on = async <T>(event: string, cb: (p: T) => void): Promise<() => void> => (await transport()).listen<T>(event, cb);

export const api = {
  getState: () => call<BridgeState>("get_state"),
  startBridge: () => call<void>("start_bridge"),
  stopBridge: () => call<void>("stop_bridge"),
  pair: () => call<void>("pair"),
  /** Not in section 9.1: ends a pairing attempt (the "Cancel" of the discoverable state). */
  cancelPair: () => call<void>("cancel_pair"),
  requestStatus: () => call<void>("request_status"),
  getSettings: () => call<Settings>("get_settings"),
  setSettings: (settings: Settings) => call<Settings>("set_settings", { settings }),
  resetEspConfig: () => call<void>("reset_esp_config"),
  getConfigSchema: () => call<ConfigKeyDef[]>("get_config_schema"),
  listDevices: () => call<{ pads: PadInfo[]; ports: PortInfo[] }>("list_devices"),
  selectPort: (id: string | null) => call<void>("select_port", { id }),
  selectPad: (id: string | null) => call<void>("select_pad", { id }),
  getLatencySummary: () => call<string[]>("get_latency_summary"),
  resetLatency: () => call<void>("reset_latency"),
  firmwareInfo: () => call<{ bundled: FirmwareManifest | null; device: string | null }>("firmware_info"),
  pickFirmware: () => call<string | null>("pick_firmware"),
  flashFirmware: (source: FlashSource, eraseNvs: boolean) => call<void>("flash_firmware", { source, erase_nvs: eraseNvs }),
  getAutostart: () => call<boolean>("get_autostart"),
  setAutostart: (on: boolean) => call<void>("set_autostart", { on }),
  launchedAtStartup: () => call<boolean>("launched_at_startup"),
  openLogsFolder: () => call<void>("open_logs_folder"),
  /** Not in section 9.1: the last 500 log lines (oldest first), so a page opened late still shows them; read before the events. */
  getLog: () => call<LogLine[]>("get_log"),
  /** Not in section 9.1: tells Rust whether the Raw report expander is open, so `live.raw` is only built then. */
  setRawReport: (on: boolean) => call<void>("set_raw_report", { on }),

  onBridgeState: (cb: (s: BridgeState) => void) => on<BridgeState>("bridge-state", cb),
  onLive: (cb: (f: LiveFrame) => void) => on<LiveFrame>("live", cb),
  onLatency: (cb: (l: LatencySecond) => void) => on<LatencySecond>("latency", cb),
  onBridgeLog: (cb: (lines: LogLine[]) => void) => on<LogLine[]>("bridge-log", cb),
  onFlashProgress: (cb: (p: FlashProgress) => void) => on<FlashProgress>("flash-progress", cb),
  /** Not in section 9.2: the shell saved settings (Start/Stop, the port the board answered on, a choice of port or pad, a `set_settings`): the whole current copy. */
  onSettingsChanged: (cb: (s: Settings) => void) => on<Settings>("settings-changed", cb),
  /** Not in section 9.2: the tray's "Pair with a Switch…" (the shell has already shown the window). The page asks before it pairs. */
  onShowPairing: (cb: () => void) => on<null>("show-pairing", () => cb()),

  window: {
    minimize: async () => (await transport()).window.minimize(),
    toggleMaximize: async () => (await transport()).window.toggleMaximize(),
    close: async () => (await transport()).window.close(),
    isMaximized: async () => (await transport()).window.isMaximized(),
    onResized: async (cb: () => void) => (await transport()).window.onResized(cb),
  },
};
