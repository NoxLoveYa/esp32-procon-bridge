import { useLive, useLatency, useStore } from "../store";
import { ms, num } from "../ui/format";
import { ImuBars } from "./ImuBars";
import { PadDiagram } from "./PadDiagram";
import { RawReport } from "./RawReport";
import { Segmented } from "./Segmented";
import { Sparkline } from "./Sparkline";
import { StickPlot } from "./StickPlot";
import { TouchpadPlot } from "./TouchpadPlot";
import { TriggerBar } from "./TriggerBar";

function PadRate() {
  const hz = useLive((s) => s.live?.pad_hz ?? null);
  return <span className="pill">{hz === null ? "no pad" : `${Math.round(hz)} Hz`}</span>;
}

/** Mini latency: the estimate of the last second and a 60 s line. The Latency section has the full numbers. */
function MiniLatency() {
  const last = useLatency((s) => s.seconds[s.seconds.length - 1] ?? null);
  return (
    <div className="mini">
      <div>
        <span className="label">Estimated latency</span>
        <div className="mini-num">{last?.est_ms != null ? ms(last.est_ms) : "n/a"}</div>
        <small className="dim">{last?.rtt_ms ? `rtt ${num(last.rtt_ms.mean)} ms` : "no ESP32 link"}</small>
      </div>
      <Sparkline />
    </div>
  );
}

/** The live controller view: the pad, both sticks, the analog triggers with their threshold, the touchpad (in joystick mode), the IMU and the raw report. */
export function LiveView() {
  const layout = useStore((s) => s.settings?.mapping.layout ?? "positional");
  const editSetting = useStore((s) => s.editSetting);
  const hasSettings = useStore((s) => s.settings !== null);
  const joystick = useStore((s) => s.settings?.mapping.touchpad.mode === "joystick");

  return (
    <section className="card live" aria-label="Live controller">
      <header className="card-head">
        <h3>Live controller</h3>
        <PadRate />
        <span className="spacer" />
        <span className="label">Switch names</span>
        <Segmented
          label="Button layout"
          value={layout}
          disabled={!hasSettings}
          options={[
            { value: "positional", label: "Positional", title: "The face buttons keep their physical place" },
            { value: "label", label: "Label", title: "The face buttons keep their letters" },
          ]}
          onChange={(v) => editSetting("mapping.layout", v)}
        />
      </header>
      <div className="live-grid">
        <div className="live-pad">
          <PadDiagram />
          <div className="triggers">
            <TriggerBar side="l2" />
            <TriggerBar side="r2" />
          </div>
        </div>
        <div className="live-side">
          <div className="sticks">
            <StickPlot which="left" />
            <StickPlot which="right" />
          </div>
          <div className="stick-legend dim">
            <span className="lg hollow" /> pad <span className="lg solid" /> sent to the Switch <span className="lg dz" /> deadzone
            {joystick && (
              <>
                <span className="lg touch" /> touchpad
              </>
            )}
          </div>
          {joystick && <TouchpadPlot />}
          <ImuBars />
        </div>
      </div>
      <MiniLatency />
      <RawReport />
    </section>
  );
}
