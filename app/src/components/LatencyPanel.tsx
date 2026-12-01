import { useLatency, useStore } from "../store";
import { EST_NOTE, LatencyTiles } from "./LatencyTiles";
import { Segmented } from "./Segmented";
import { TimeSeries } from "./TimeSeries";

/** The Latency section: the numbers of the last second, the graph of the last minute or two, "Copy summary" and "Reset". */
export function LatencyPanel() {
  const running = useStore((s) => s.bridge?.running ?? false);
  const known = useStore((s) => s.bridge !== null);
  const span = useStore((s) => s.ui.graphSpan);
  const setGraphSpan = useStore((s) => s.setGraphSpan);
  const copySummary = useStore((s) => s.copySummary);
  const resetLatency = useStore((s) => s.resetLatency);
  const empty = useLatency((s) => s.seconds.length === 0);

  return (
    <div className="panel latency-panel">
      <header className="panel-head">
        <h2>Latency</h2>
        <span className="spacer" />
        <button onClick={() => void copySummary()} title="Copies the summary text of the run so far, in the format of the Python --latency report">
          Copy summary
        </button>
        <button onClick={() => void resetLatency()} title="Starts the summary and the graph again">
          Reset
        </button>
      </header>

      {known && !running && <p className="hint">The bridge is stopped. Latency is measured while it runs.</p>}
      {running && empty && <p className="hint ok">Measuring. The first numbers arrive after a second.</p>}

      <LatencyTiles />
      <p className="small faint note">{EST_NOTE}</p>

      <section className="card" aria-label="Latency over time">
        <header className="card-head">
          <h3>Over time</h3>
          <span className="spacer" />
          <span className="label">Span</span>
          <Segmented
            label="Graph span"
            value={String(span) as "60" | "120"}
            options={[
              { value: "60", label: "1 min" },
              { value: "120", label: "2 min" },
            ]}
            onChange={(v) => setGraphSpan(v === "120" ? 120 : 60)}
          />
        </header>
        <TimeSeries />
      </section>
    </div>
  );
}
