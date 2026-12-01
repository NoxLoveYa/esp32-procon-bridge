import type { BridgeState, LatencySecond, LiveFrame, TouchCfg } from "../api";
import { busName } from "./format";
import { playerNumber } from "./leds";
import { describe, type PhaseView, type Tone } from "./phase";

/**
 * What the Live screen says in words, with no React in it: the one line of the title bar, the status band (a headline, the player
 * lights and the chain controller → ESP32 board → Switch with a short state each), and the numbers of the latency card.
 */

type Controller = NonNullable<BridgeState["controller"]>;

/** The short name of the pad: the name the controller reports is long ("DualSense Wireless Controller"). */
export function padName(c: Controller): string {
  if (c.vid === 0x1b1c) return "SCUF Omega";
  return c.layout === "ds4" ? "DualShock 4" : "DualSense";
}

/** The title bar's summary: "DualSense → Switch". */
export const summaryLine = (b: BridgeState | null): string => `${b?.controller ? padName(b.controller) : "No controller"} → Switch`;

export type NodeState = "ok" | "busy" | "warn" | "off";

export interface ChainNode {
  key: "pad" | "esp" | "switch";
  title: string;
  /** Two short lines under the title. */
  line1: string;
  line2: string;
  state: NodeState;
  /** The longer text for the tooltip: the diagnostics that left the home cards (USB id, chip, BD address). */
  detail: string;
}

const hex4 = (n: number) => n.toString(16).toUpperCase().padStart(4, "0");

function padNode(b: BridgeState, padHz: number | null): ChainNode {
  const c = b.controller;
  if (c) {
    return {
      key: "pad",
      title: padName(c),
      line1: `${busName(c.bus)}${padHz ? ` · ${Math.round(padHz)} Hz` : ""}`,
      line2: c.calibration === "device" ? "Motion: calibrated" : "Motion: standard values",
      state: "ok",
      detail: `${c.name} · ${hex4(c.vid)}:${hex4(c.pid)} · ${c.calibration === "device" ? "motion sensor calibrated by the controller" : "standard motion sensor values"}`,
    };
  }
  // STATUS 0 with no controller is the firmware's standby, not a fault
  const standby = b.running && b.esp?.status?.state === 0;
  return {
    key: "pad",
    title: "No controller",
    line1: b.running ? "Not found" : "Bridge off",
    line2: standby ? "Standing by" : "",
    state: !b.running || standby ? "off" : "warn",
    detail: b.controller_hint ?? "No controller is open.",
  };
}

function espNode(b: BridgeState): ChainNode {
  const title = "ESP32 board";
  const off = (line1: string, state: NodeState = "off", detail = line1): ChainNode => ({ key: "esp", title, line1, line2: "", state, detail });
  if (b.phase === "detecting") return off("Reading the chip", "busy");
  if (!b.running) return off("Bridge off");
  if (b.phase === "flashing") return off("Flashing", "busy");
  const p = b.link_problem;
  const esp = b.esp;
  if (p?.kind === "port-busy") return off(`${esp?.port ?? b.candidates.ports[0]?.name ?? "Port"} in use`, "warn", p.message);
  if (p?.kind === "no-firmware-answer") return off("No bridge firmware", "warn", p.message);
  if (p) return off("Link problem", "warn", p.message);
  if (!esp) return b.candidates.ports.length > 0 ? off("Opening…", "busy") : off("Not found", "warn", "No USB-serial board found. Plug in the ESP32.");
  const info = esp.info;
  const fw = esp.firmware ? `Firmware ${esp.firmware}` : "Firmware unknown";
  const detail = [esp.port, esp.chip, info?.board_id, info?.bd_addr ? `BD address ${info.bd_addr}` : null].filter(Boolean).join(" · ");
  if (!esp.status) return { key: "esp", title, line1: `${esp.port} · waiting`, line2: fw, state: "busy", detail };
  return { key: "esp", title, line1: `${esp.port} · ready`, line2: esp.firmware_outdated ? "Firmware is old" : fw, state: esp.firmware_outdated ? "warn" : "ok", detail };
}

function switchNode(b: BridgeState): ChainNode {
  const status = b.esp?.status ?? null;
  const node = (line1: string, line2: string, state: NodeState): ChainNode => ({ key: "switch", title: "Switch", line1, line2, state, detail: [line1, line2].filter(Boolean).join(" · ") });
  if (!status) return node(b.running ? "No link" : "Bridge off", "", "off");
  const n = playerNumber(status.leds);
  switch (status.state) {
    case 0: return b.controller ? node("Not connected", "Press a button", "off") : node("Standby", "Hidden for now", "off");
    case 1: return node("Ready to pair", "Look in Change Grip/Order", "busy");
    case 2:
    case 3: return node("Connecting…", "", "busy");
    default: return node("Connected", n ? `Player ${n}` : "", "ok");
  }
}

export const chainOf = (b: BridgeState, padHz: number | null): ChainNode[] => [padNode(b, padHz), espNode(b), switchNode(b)];

export interface Band {
  title: string;
  /** The line under the title (the phase's detail), or "everything is connected" while playing. */
  sub: string | null;
  tone: Tone;
  action: PhaseView["action"];
  flashing: boolean;
  /** The STATUS player byte, for the lights; null when the Switch has set none (not connected, or the board has not answered). */
  leds: number | null;
  playing: boolean;
  chain: ChainNode[];
}

/** The status band: the headline of `describe` (the standby sentence included), except that a bridge that streams says "Playing on the Switch". */
export function bandOf(b: BridgeState, padHz: number | null): Band {
  const view = describe(b);
  const playing = view.tone === "ok" && b.esp?.status?.state === 4;
  return {
    title: playing ? "Playing on the Switch" : view.headline,
    sub: playing ? "everything is connected" : view.detail,
    tone: view.tone,
    action: view.action,
    flashing: b.phase === "flashing",
    // the lights the Switch set; all off (a Switch that is not connected) shows no row of dead lights
    leds: b.esp?.status && b.esp.status.leds !== 0 ? b.esp.status.leds : null,
    playing,
    chain: chainOf(b, padHz),
  };
}

export interface LatencyParts {
  est: number | null;
  rtt: number | null;
  pc: number | null;
  /** What the board adds: the wait for the report gap plus the Bluetooth enqueue. */
  board: number | null;
}

export function latencyParts(s: LatencySecond | null): LatencyParts {
  if (!s) return { est: null, rtt: null, pc: null, board: null };
  return {
    est: s.est_ms,
    rtt: s.rtt_ms?.mean ?? null,
    pc: s.pc_ms?.mean ?? null,
    board: s.esp ? (s.esp.wait_avg_us + s.esp.enq_avg_us) / 1000 : null,
  };
}

/** The line of the touchpad card under its heading: what the pad does. */
export function touchHeading(t: Pick<TouchCfg, "mode" | "stick">): string {
  return t.mode === "default" ? "Capture button" : `Moves the ${t.stick} stick`;
}

/** The numbers of the touchpad card, from a live frame: how fast the finger slides and how far that pushes the stick. */
export function touchReadout(live: LiveFrame | null, t: Pick<TouchCfg, "mode">): string {
  if (!live) return "no controller";
  const down = live.ps.touch[0][0];
  if (t.mode !== "joystick" || !live.touch) return down ? "Finger on the pad" : "No finger on the pad";
  if (!down) return "No finger on the pad";
  return `Finger now: ${Math.round(live.touch.m * 100)} % → push ${Math.round(Math.hypot(live.touch.out[0], live.touch.out[1]) * 100)} %`;
}
