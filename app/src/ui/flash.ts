import type { BoardChoice, BridgeState, BundleBoard, DetectView, EspInfo, FirmwareManifest, FlashProgress } from "../api";

/**
 * What the Firmware section shows of a flash, from the `flash-progress` events (docs/APP-DESIGN.md section 8): the stage in words,
 * one percentage over the whole job, the steps with the one in progress, and the board hint after a failed sync. Also the board:
 * where it came from, which bundled image fits it, what the firmware said of itself (INFO) and whether flashing is allowed
 * (docs/V2-DESIGN.md sections 5.6 and 5.7). Pure.
 */

export type Stage = FlashProgress["stage"];

/** The steps in the order a job runs them. "erasing" only runs when the pairing is erased. */
export const STEPS: { stage: Exclude<Stage, "error">; label: string }[] = [
  { stage: "connecting", label: "Connect" },
  { stage: "erasing", label: "Erase" },
  { stage: "writing", label: "Write" },
  { stage: "verifying", label: "Verify" },
  { stage: "resetting", label: "Restart" },
  { stage: "done", label: "Done" },
];

/** The wording of the failed-sync hint (docs/LATENCY.md). Shown when the error sentence names the BOOT button. */
export const BOARD_HINT = "Hold BOOT, tap EN, release BOOT, then Retry.";

export const ERASE_WARNING =
  "Erasing forgets the Switch this ESP32 is paired with and puts every ESP32 setting back to its firmware default. You will have to pair again.";
export const KEEP_NOTE = "A normal flash keeps the paired Switch and the ESP32 settings.";

export interface StepView {
  stage: Exclude<Stage, "error">;
  label: string;
  state: "done" | "now" | "todo";
}

export interface FlashView {
  /** A job is in flight: nothing else may start. */
  active: boolean;
  done: boolean;
  failed: boolean;
  /** "Writing firmware.bin" */
  stageText: string;
  /** 0..100 over the whole job; null when Rust has not said a total yet (an indeterminate bar). */
  pct: number | null;
  /** "412 KB of 908 KB", or null without a total. */
  bytesText: string | null;
  steps: StepView[];
  /** The BOOT/EN steps, only for a failure to reach the ROM bootloader. */
  boardHint: string | null;
  message: string | null;
}

/** 1536 -> "1.5 KB". Below 1 KB whole bytes; from 1 MB, MB with one decimal. */
export function formatBytes(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "0 B";
  if (n < 1024) return `${Math.round(n)} B`;
  if (n < 1024 * 1024) return `${n >= 100 * 1024 ? Math.round(n / 1024) : Math.round((n / 1024) * 10) / 10} KB`;
  return `${Math.round((n / (1024 * 1024)) * 10) / 10} MB`;
}

/** `0x10000`: how the docs write a flash offset. */
export const hexOffset = (n: number): string => `0x${n.toString(16).toUpperCase()}`;

/** The BOOT/EN instruction when an error sentence says the ROM bootloader could not be reached, else null. */
export function boardHintFor(message: string | null): string | null {
  return message !== null && /\bBOOT\b/.test(message) ? BOARD_HINT : null;
}

/** The error sentence without the hint it already carries, so the hint is not shown twice. */
export function withoutHint(message: string | null): string | null {
  if (message === null) return null;
  const cut = message.replace(BOARD_HINT, "").replace(/\s+/g, " ").trim();
  return cut === "" ? null : cut;
}

function stageText(p: FlashProgress): string {
  switch (p.stage) {
    case "connecting": return "Connecting to the ESP32…";
    case "erasing": return "Erasing pairing and settings…";
    case "writing": return p.segment ? `Writing ${p.segment}` : "Writing firmware…";
    case "verifying": return "Verifying what was written…";
    case "resetting": return "Restarting the board…";
    case "done": return "Done";
    case "error": return "Flash failed";
  }
}

export function flashView(p: FlashProgress | null, erase: boolean): FlashView {
  if (!p) {
    return { active: false, done: false, failed: false, stageText: "", pct: null, bytesText: null, steps: [], boardHint: null, message: null };
  }
  const failed = p.stage === "error";
  const done = p.stage === "done";
  const known = p.total > 0;
  const pct = done ? 100 : known ? Math.max(0, Math.min(100, Math.round((p.done / p.total) * 100))) : null;
  const order = STEPS.filter((s) => erase || s.stage !== "erasing");
  const at = order.findIndex((s) => s.stage === p.stage);
  return {
    active: !failed && !done,
    done,
    failed,
    stageText: stageText(p),
    pct,
    bytesText: known && !done ? `${formatBytes(p.done)} of ${formatBytes(p.total)}` : null,
    steps: failed ? [] : order.map((s, i) => ({ ...s, state: i < at || done ? "done" : i === at ? "now" : "todo" })),
    boardHint: failed ? boardHintFor(p.message) : null,
    message: failed ? withoutHint(p.message) : p.message,
  };
}

/**
 * A flash blocks the others while its job runs: no `done` or `error` yet (or the bridge itself says it is flashing). Reading the chip
 * holds the port the same way, so it blocks a flash too.
 */
export const flashBusy = (p: FlashProgress | null, phase: string | null | undefined): boolean =>
  phase === "flashing" || phase === "detecting" || (p !== null && p.stage !== "done" && p.stage !== "error");

export interface Versions {
  text: string;
  tone: "ok" | "warn" | "";
}

/**
 * Whether the board runs the bundled image. The device version comes from the firmware's INFO frame; a legacy firmware (0.2.x) only prints
 * it when it restarts while the app holds the port. `deviceImpl` is the implementation INFO named: the same version number of another
 * implementation is not the same image.
 */
export function versionStatus(bundled: FirmwareManifest | null, device: string | null, outdated: boolean, deviceImpl: "c" | "rust" | null = null): Versions {
  if (outdated) return { text: "Older than this app", tone: "warn" };
  if (!bundled) return { text: "", tone: "" };
  if (device === null) return { text: "Version unknown until the ESP32 restarts", tone: "" };
  const other = deviceImpl !== null && bundled.impl !== "unknown" && deviceImpl !== bundled.impl;
  if (other) return { text: `Runs ${implText(deviceImpl)} ${device}, the bundled image is ${implText(bundled.impl)} ${bundled.version}`, tone: "warn" };
  return device === bundled.version ? { text: "Up to date", tone: "ok" } : { text: `Runs ${device}, the bundled image is ${bundled.version}`, tone: "warn" };
}

// --- the board -----------------------------------------------------------------------------------------------------------------

/** `c` -> "C", `rust` -> "Rust"; anything else (a code of a later protocol revision, a schema 1 bundle) is "unknown". */
export const implText = (i: "c" | "rust" | "unknown" | null | undefined): string => (i === "c" ? "C" : i === "rust" ? "Rust" : "unknown");

/** Where the board came from, in a phrase for the Board card. `legacy`: the firmware did not answer INFO (protocol 1). */
export function boardSourceText(b: BoardChoice, legacy: boolean): string {
  switch (b.source) {
    case "override": return "chosen by you";
    case "firmware": return "reported by the firmware";
    case "detected": return "read from the chip";
    case "assumed":
      return legacy
        ? "assumed: this firmware is too old to report its board, and it only ever ran on this one"
        : "assumed: it is the only board that uses this USB-serial chip";
  }
}

/** A guess, not a fact: "Detect board" turns it into one. */
export const boardIsGuess = (b: BoardChoice | null): boolean => b !== null && b.source === "assumed";

/** The images of one board in the bundle, or null when the bundle (or this board in it) is missing. */
export function bundledBoard(bundled: FirmwareManifest | null, id: string | null): BundleBoard | null {
  if (!bundled || id === null) return null;
  return bundled.boards.find((b) => b.id === id) ?? null;
}

export interface ImageView {
  text: string;
  tone: "ok" | "warn" | "";
  /** The images that would be written for this board; empty when none. */
  segments: BundleBoard["segments"];
}

/** Which bundled image goes to the chosen board. */
export function imageFor(bundled: FirmwareManifest | null, board: BoardChoice | null, unsupported = false): ImageView {
  if (!bundled) return { text: "none in this build: flash from a file", tone: "", segments: [] };
  if (board === null && unsupported) return { text: "none: no image can run on this chip", tone: "warn", segments: [] };
  if (board === null) return { text: "chosen when you flash: the app reads the chip first", tone: "", segments: bundled.segments };
  const entry = bundledBoard(bundled, board.id);
  if (!entry) return { text: `none for ${board.name} in this build: flash from a file`, tone: "warn", segments: [] };
  const what = `${implText(bundled.impl)} ${bundled.version}`;
  return { text: `${what} for ${entry.name ?? entry.id} · ${entry.flash_size} flash`, tone: "ok", segments: entry.segments };
}

export interface FlashGate {
  /** Why "Flash bundled firmware" is off; null = allowed. */
  bundled: string | null;
  /** Why "Flash from file" is off; null = allowed. */
  file: string | null;
}

/**
 * A chip that was read and cannot run the bridge flashes nothing (no image can work on it); a board this app has no files for needs a
 * choice first; the bundled image needs an image for the chosen board. Everything else is allowed: the flash reads the chip again and
 * refuses a mismatch before it writes.
 */
export function flashGate(bridge: BridgeState | null, bundled: FirmwareManifest | null): FlashGate {
  const board = bridge?.board ?? null;
  if (bridge && board === null && bridge.detect.status === "unsupported") {
    const why = bridge.detect.message ?? "This chip cannot run the bridge.";
    return { bundled: why, file: why };
  }
  if (board && !board.known) {
    const why = `This app has no files for the board "${board.id}": choose a board in the list first.`;
    return { bundled: why, file: why };
  }
  if (!bundled) return { bundled: "This build has no bundled firmware", file: null };
  if (board && !bundledBoard(bundled, board.id)) return { bundled: `This build has no bundled image for ${board.name}`, file: null };
  return { bundled: null, file: null };
}

export interface DetectLine {
  text: string;
  tone: "ok" | "warn" | "error" | "";
}

/** What "Detect board" says now: the reading in progress, what it found, why it cannot be used, or why it failed. */
export function detectLine(d: DetectView): DetectLine | null {
  switch (d.status) {
    case "idle": return null;
    case "running": return { text: "Reading the chip… the ESP32 restarts and the Switch link drops for a few seconds.", tone: "" };
    case "found": {
      const names = d.candidates.map((c) => c.name).join(", ");
      return { text: names ? `The chip fits: ${names}.` : "The chip was read.", tone: "ok" };
    }
    case "unsupported": return { text: d.message ?? "This chip cannot run the bridge.", tone: "error" };
    case "failed": return { text: d.message ?? "The chip could not be read.", tone: "warn" };
  }
}

/** `ESP32 v3.1, 4MB, 2 cores · MAC 7c:bb:8a:13:d7:20`: what espflash read. */
export function chipFacts(d: DetectView): string | null {
  if (!d.facts) return null;
  return d.facts.mac ? `${d.facts.summary} · MAC ${d.facts.mac}` : d.facts.summary;
}

/** `0.3.0 · C · a1b2c3d`, with the flags of a debug or uncommitted build. */
export function firmwareText(version: string | null, info: EspInfo | null, protocol: number | null, hasStatus: boolean): string {
  if (info) {
    const parts = [info.version, implText(info.implementation)];
    if (info.build_tag) parts.push(info.build_tag);
    if (info.debug_build) parts.push("debug build");
    if (info.dirty_build) parts.push("built from uncommitted changes");
    return parts.join(" · ");
  }
  if (protocol === 1) return version ? `${version} · legacy firmware (protocol 1)` : "legacy firmware (protocol 1): the version shows when the ESP32 restarts";
  return hasStatus ? "asking the firmware…" : "not known yet";
}

/** `ESP32 v3.1` from INFO, else the chip name the app has. */
export const chipText = (chip: string, info: EspInfo | null): string => {
  const name = (info?.chip ?? chip).toUpperCase();
  return info?.chip_revision ? `${name} ${info.chip_revision}` : name;
};

/** `7C:BB:8A:13:D7:21`, or why there is none. */
export const bdAddrText = (info: EspInfo | null): string => (info === null ? "not known yet" : (info.bd_addr ?? "not known yet: Bluetooth has not started"));

/** The manifest's `git` field: a short sha, `-dirty` when the image was built from uncommitted changes. */
export function gitText(git: string): { sha: string; dirty: boolean } {
  const dirty = git.endsWith("-dirty");
  return { sha: dirty ? git.slice(0, -"-dirty".length) : git, dirty };
}

/** The start of a sha256 for a narrow table; the whole hash stays in the tooltip. */
export const shortHash = (hash: string, n = 12): string => (hash.length > n ? `${hash.slice(0, n)}…` : hash);
