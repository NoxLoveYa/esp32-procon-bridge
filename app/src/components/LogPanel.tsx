import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useLog, useStore } from "../store";
import { clock } from "../ui/format";
import { FILTERS, atBottom, countText, filterLines, linesText, lineTone, type LogFilter } from "../ui/log";
import { Segmented } from "./Segmented";

/**
 * The Log section: the last 500 lines (the ESP32's LOG frames and the app's own), a filter, "Copy" and "Open logs folder". The
 * list follows new lines while it is at its end and keeps its place while you read further up.
 */
export function LogPanel() {
  const lines = useLog((s) => s.lines);
  const say = useStore((s) => s.say);
  const openLogs = useStore((s) => s.openLogs);
  const [filter, setFilter] = useState<LogFilter>("all");
  const [pinned, setPinned] = useState(true);
  const list = useRef<HTMLDivElement>(null);
  const shown = filterLines(lines, filter);

  // follow the newest line while pinned to the end
  useLayoutEffect(() => {
    const el = list.current;
    if (el && pinned) el.scrollTop = el.scrollHeight;
  }, [shown.length, shown[shown.length - 1], pinned]);

  // the list is already at its end when the section opens
  useEffect(() => setPinned(true), [filter]);

  const copy = async () => {
    try {
      await globalThis.navigator.clipboard.writeText(linesText(shown));
      say(shown.length === 1 ? "Copied 1 line." : `Copied ${shown.length} lines.`);
    } catch (e) {
      say(`Could not copy the log: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  return (
    <div className="panel log-panel">
      <header className="panel-head">
        <h2>Log</h2>
        <span className="dim small">{countText(shown.length, lines.length)}</span>
        <span className="spacer" />
        <Segmented label="Log source" value={filter} options={FILTERS} onChange={setFilter} />
        <button onClick={() => void copy()} disabled={shown.length === 0}>
          Copy
        </button>
        <button onClick={() => void openLogs()} title="Opens the folder with the log files (one per day, the last seven are kept)">
          Open logs folder
        </button>
      </header>

      <div
        className="log-lines mono"
        ref={list}
        role="log"
        aria-label="Bridge log"
        tabIndex={0}
        onScroll={(e) => {
          const el = e.currentTarget;
          setPinned(atBottom(el.scrollTop, el.clientHeight, el.scrollHeight));
        }}
      >
        {shown.length === 0 ? (
          <p className="log-empty dim">{lines.length === 0 ? "Nothing logged yet. Lines appear when the bridge starts." : "No lines from this source."}</p>
        ) : (
          shown.map((l, i) => (
            <div key={`${l.t}-${i}`} className={`log-line ${l.source} ${lineTone(l)}`}>
              <span className="log-time faint">{clock(l.t)}</span>
              <span className="log-src">{l.source === "esp32" ? "esp32" : "app"}</span>
              <span className="log-text">{l.text}</span>
            </div>
          ))
        )}
      </div>
      {!pinned && shown.length > 0 && (
        <button
          className="log-jump"
          onClick={() => {
            const el = list.current;
            if (el) el.scrollTop = el.scrollHeight;
            setPinned(true);
          }}
        >
          Jump to newest
        </button>
      )}
    </div>
  );
}
