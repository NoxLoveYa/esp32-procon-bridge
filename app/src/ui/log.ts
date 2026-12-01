import type { LogLine } from "../api";
import { clock } from "./format";

/** The Log section's pure parts: the filter, the text a line has when copied, and the tone a line gets. */

export type LogFilter = "all" | "esp32" | "app";

export const FILTERS: { value: LogFilter; label: string }[] = [
  { value: "all", label: "All" },
  { value: "esp32", label: "ESP32" },
  { value: "app", label: "App" },
];

export function filterLines(lines: readonly LogLine[], filter: LogFilter): readonly LogLine[] {
  return filter === "all" ? lines : lines.filter((l) => l.source === filter);
}

/** `12:30:01.250 [esp32] procon-bridge 0.4.0 boot`: the same shape the log file has. */
export const lineText = (l: LogLine): string => `${clock(l.t)} [${l.source}] ${l.text}`;

export const linesText = (lines: readonly LogLine[]): string => lines.map(lineText).join("\n");

/** A line that reports a problem is drawn in the warning colour; this is a hint for the eye, not a severity from the backend. */
export function lineTone(l: LogLine): "" | "warn" {
  return /\b(fail(ed|s|ure)?|error|refused|rejected|lost|timeout|timed out|busy|no status|write fails)\b/i.test(l.text) ? "warn" : "";
}

/** "3 lines", "1 line", "3 of 120 lines" when a filter hides some. */
export function countText(shown: number, total: number): string {
  const noun = (n: number) => (n === 1 ? "line" : "lines");
  return shown === total ? `${total} ${noun(total)}` : `${shown} of ${total} ${noun(total)}`;
}

/** True when a scroller is at (or within `slack` px of) its end: the log then follows new lines instead of keeping its place. */
export const atBottom = (scrollTop: number, clientHeight: number, scrollHeight: number, slack = 24): boolean => scrollHeight - scrollTop - clientHeight <= slack;
