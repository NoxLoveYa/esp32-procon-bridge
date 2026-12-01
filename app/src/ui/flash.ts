import type { FirmwareManifest, FlashProgress } from "../api";

/**
 * What the Firmware section shows of a flash, from the `flash-progress` events (docs/APP-DESIGN.md section 8): the stage in words,
 * one percentage over the whole job, the steps with the one in progress, and the board hint after a failed sync. Pure.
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

/** A flash blocks the others while its job runs: no `done` or `error` yet (or the bridge itself says it is flashing). */
export const flashBusy = (p: FlashProgress | null, phase: string | null | undefined): boolean => phase === "flashing" || (p !== null && p.stage !== "done" && p.stage !== "error");

export interface Versions {
  text: string;
  tone: "ok" | "warn" | "";
}

/** Whether the board runs the bundled image: the device version is only known after it booted while the app held the port. */
export function versionStatus(bundled: FirmwareManifest | null, device: string | null, outdated: boolean): Versions {
  if (outdated) return { text: "Older than this app", tone: "warn" };
  if (!bundled) return { text: "", tone: "" };
  if (device === null) return { text: "Version unknown until the ESP32 restarts", tone: "" };
  return device === bundled.version ? { text: "Up to date", tone: "ok" } : { text: `Runs ${device}, the bundled image is ${bundled.version}`, tone: "warn" };
}

/** The manifest's `git` field: a short sha, `-dirty` when the image was built from uncommitted changes. */
export function gitText(git: string): { sha: string; dirty: boolean } {
  const dirty = git.endsWith("-dirty");
  return { sha: dirty ? git.slice(0, -"-dirty".length) : git, dirty };
}

/** The start of a sha256 for a narrow table; the whole hash stays in the tooltip. */
export const shortHash = (hash: string, n = 12): string => (hash.length > n ? `${hash.slice(0, n)}…` : hash);
