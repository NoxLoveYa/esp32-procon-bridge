import type { BridgeState, Phase } from "../api";
import { playerNumber } from "./leds";

/** What the bridge state means for the person, in one headline, one tone and one action (docs/APP-DESIGN.md section 10.3). */

export type Tone = "neutral" | "ok" | "busy" | "warn" | "error";
export type ActionKind = "start" | "stop" | "pair" | "cancel-pair" | "retry" | "flash";

export interface PhaseView {
  headline: string;
  /** A second sentence: what the backend or the hint adds. */
  detail: string | null;
  tone: Tone;
  action: { kind: ActionKind; label: string } | null;
  /** The one word of the title bar. */
  word: string;
  /** The dot of the title bar: the classes of `.dot`. */
  dot: "" | "live" | "standby" | "warn" | "error";
}

export const HOLDERS = "Close the headless bridge, the PlatformIO monitor, the Arduino IDE or a flasher that uses it.";
/** STATUS 0 while the app runs with no controller: the firmware pages the Switch only while INPUT arrives. */
export const STANDBY = "Standby: connect a controller to show up on the Switch";
export const PAIR_STEPS = "on the Switch 2 open Controllers › Change Grip/Order, then press L + R";

const WORDS: Record<Phase, string> = {
  stopped: "Stopped",
  searching: "Searching",
  "link-open": "Connecting",
  ready: "Ready",
  streaming: "Streaming",
  flashing: "Flashing",
  detecting: "Detecting",
  error: "Error",
};

function dotOf(phase: Phase): PhaseView["dot"] {
  switch (phase) {
    case "streaming": return "live";
    case "ready": return "standby";
    case "searching":
    case "link-open":
    case "detecting":
    case "flashing": return "warn";
    case "error": return "error";
    default: return "";
  }
}

const act = (kind: ActionKind, label: string) => ({ kind, label });

export function describe(b: BridgeState): PhaseView {
  const view = (headline: string, tone: Tone, action: PhaseView["action"], detail: string | null = null): PhaseView => ({
    headline,
    detail,
    tone,
    action,
    word: WORDS[b.phase],
    dot: dotOf(b.phase),
  });

  // The port is released while espflash reads the chip, whether the bridge runs or not.
  if (b.phase === "detecting") return view("Reading the chip of the board: the ESP32 restarts", "busy", null);
  if (!b.running) return view("Stopped", "neutral", act("start", "Start"));
  if (b.phase === "flashing") return view("Flashing firmware: do not unplug the board", "busy", null);
  if (b.error) return view(b.error, "error", act("retry", "Retry"));

  const esp = b.esp;
  const status = esp?.status ?? null;
  const problem = b.link_problem;

  if (!esp && b.candidates.ports.length === 0) {
    return view("No ESP32 found: plug in the board (CP2102 or CH340 USB-serial)", "warn", null, problem?.message ?? null);
  }
  if (problem?.kind === "port-busy") {
    const port = esp?.port ?? b.candidates.ports[0]?.name ?? "The COM port";
    return view(`${port} is used by another program`, "warn", act("retry", "Retry"), problem.message || HOLDERS);
  }
  // A chip that was read and cannot run the bridge: flashing would not help, so no flash action
  if (b.board === null && b.detect.status === "unsupported") {
    return view("This board's chip cannot run the bridge", "warn", null, b.detect.message);
  }
  if (problem?.kind === "no-firmware-answer") {
    return view("The board answers but runs no bridge firmware", "warn", act("flash", "Flash firmware"), problem.message);
  }
  if (problem && (problem.kind === "lost" || problem.kind === "write-fails")) {
    return view(problem.message || "The link to the ESP32 failed", "warn", act("retry", "Retry"));
  }
  if (esp?.firmware_outdated) {
    return view("The ESP32 firmware is older than this app", "warn", act("flash", "Flash firmware"));
  }
  if (b.pairing.step === "asking") return view("Asking the ESP32 to become discoverable…", "busy", act("cancel-pair", "Cancel"));
  if (b.pairing.step === "discoverable" || status?.state === 1) {
    return view(`Discoverable: ${PAIR_STEPS}`, "busy", act("cancel-pair", "Cancel"), b.pairing.message);
  }
  if (b.pairing.step === "failed") {
    return view(b.pairing.message || "Pairing failed", "warn", act("pair", "Pair…"));
  }
  if (!b.controller) {
    // STATUS 0 with no controller to send INPUT: the firmware keeps out of the Switch's sight (standby).
    if (status?.state === 0) return view(STANDBY, "neutral", null, b.controller_hint);
    return view("No controller: connect the SCUF receiver in PS5 mode, a DualSense or a DualShock 4", "warn", null, b.controller_hint);
  }
  if (!esp) return view("Looking for the ESP32…", "busy", null);
  if (!status) return view("Waiting for the ESP32 to answer…", "busy", null);

  switch (status.state) {
    case 0: return view("ESP32 ready, Switch not connected: press a button on the controller to reconnect", "neutral", act("pair", "Pair…"));
    case 2: return view("Connecting to the Switch…", "busy", null);
    case 3: return view("Handshake with the Switch…", "busy", null);
    default: {
      const n = playerNumber(status.leds);
      return view(n ? `Streaming · player ${n}` : "Streaming", "ok", act("stop", "Stop"));
    }
  }
}
