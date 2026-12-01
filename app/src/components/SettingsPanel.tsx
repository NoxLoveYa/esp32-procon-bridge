import { useEffect, useState, type ReactNode } from "react";
import { setSettingsValidator, useStore } from "../store";
import { DEADZONE_STEP, DEADZONE_TOP, THRESHOLD_MAX, THRESHOLD_MIN, espRows, validateSetting } from "../ui/settingsForm";
import { ConfigRow } from "./ConfigRow";
import { DevicesPanel } from "./DevicesPanel";
import { NumberField } from "./NumberField";
import { Segmented } from "./Segmented";
import { Slider } from "./Slider";

// The store's own check covers the same ranges; this one adds the devices and the "one of the options" rule of a key.
setSettingsValidator(validateSetting);

/** The four face buttons: where the layouts differ (pc/README.md, "Button mapping"). Everything else maps the same. */
const FACE: { ps: string; positional: string; label: string }[] = [
  { ps: "Cross (bottom)", positional: "B", label: "A" },
  { ps: "Circle (right)", positional: "A", label: "B" },
  { ps: "Square (left)", positional: "Y", label: "X" },
  { ps: "Triangle (top)", positional: "X", label: "Y" },
];

function Row({ title, hint, children }: { title: string; hint?: string; children: ReactNode }) {
  return (
    <div className="set-row">
      <div className="cfg-text">
        <b>{title}</b>
        {hint && <small className="dim">{hint}</small>}
      </div>
      <div className="cfg-control">{children}</div>
    </div>
  );
}

function MappingCard() {
  const mapping = useStore((s) => s.settings?.mapping ?? null);
  const schema = useStore((s) => s.schema);
  const controller = useStore((s) => s.bridge?.controller ?? null);
  const editSetting = useStore((s) => s.editSetting);
  if (!mapping) return null;
  // the Omega receiver has no motors: rumble is not an option there
  const noMotors = controller?.vid === 0x1b1c;
  const check = (path: string) => (v: number) => validateSetting(path, v, schema);

  return (
    <section className="card" aria-label="Mapping">
      <header className="card-head">
        <h3>Mapping</h3>
        <span className="dim small">Applies at once, while you play.</span>
      </header>
      <div className="set-rows">
        <Row title="Button layout" hint="Positional keeps the face buttons where they are on the pad. Label keeps their letters.">
          <Segmented
            label="Button layout"
            value={mapping.layout}
            options={[
              { value: "positional", label: "Positional" },
              { value: "label", label: "Label" },
            ]}
            onChange={(v) => editSetting("mapping.layout", v)}
          />
          <table className="map" aria-label="Face buttons by layout">
            <thead>
              <tr>
                <th>PlayStation</th>
                <th className={mapping.layout === "positional" ? "on" : ""}>Positional</th>
                <th className={mapping.layout === "label" ? "on" : ""}>Label</th>
              </tr>
            </thead>
            <tbody>
              {FACE.map((f) => (
                <tr key={f.ps}>
                  <td>{f.ps}</td>
                  <td className={mapping.layout === "positional" ? "on" : ""}>{f.positional}</td>
                  <td className={mapping.layout === "label" ? "on" : ""}>{f.label}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </Row>
        <Row title="Stick deadzone" hint={`The centre of a stick that sends no movement. 0 is none; the largest is ${DEADZONE_TOP}.`}>
          <Slider
            label="Stick deadzone"
            value={mapping.deadzone}
            min={0}
            max={DEADZONE_TOP}
            step={DEADZONE_STEP}
            format={(v) => v.toFixed(2)}
            onChange={(v) => editSetting("mapping.deadzone", Math.round(v * 100) / 100)}
          />
        </Row>
        <Row title="Trigger threshold" hint="How far L2 or R2 must be pressed to count as ZL or ZR (0 to 255). The live view shows the mark.">
          <div className="slider-field">
            <Slider
              label="Trigger threshold"
              value={mapping.trigger_threshold}
              min={THRESHOLD_MIN}
              max={THRESHOLD_MAX}
              step={1}
              showValue={false}
              onChange={(v) => editSetting("mapping.trigger_threshold", v)}
            />
            <NumberField short label="Trigger threshold, exact value" value={mapping.trigger_threshold} integer validate={check("mapping.trigger_threshold")} onChange={(v) => editSetting("mapping.trigger_threshold", v)} />
          </div>
        </Row>
        <Row title="Rumble" hint={noMotors ? "The SCUF Omega receiver has no motors: there is nothing to rumble." : "Passes the Switch's rumble on to the controller's motors."}>
          <button type="button" role="switch" aria-checked={noMotors ? false : mapping.rumble} aria-label="Rumble" className="switch" disabled={noMotors} onClick={() => editSetting("mapping.rumble", !mapping.rumble)} />
        </Row>
      </div>
    </section>
  );
}

function EspLinkCard() {
  const settings = useStore((s) => s.settings);
  const schema = useStore((s) => s.schema);
  const config = useStore((s) => s.bridge?.config);
  const linked = useStore((s) => s.bridge?.esp?.status != null);
  const editSetting = useStore((s) => s.editSetting);
  const resetEspKey = useStore((s) => s.resetEspKey);
  const resetEsp = useStore((s) => s.resetEsp);
  const [ask, setAsk] = useState(false);
  if (!settings) return null;
  const rows = espRows(schema, settings, config);
  const anySet = rows.some((r) => r.set !== null);

  return (
    <section className="card" aria-label="ESP32 link">
      <header className="card-head">
        <h3>ESP32 link</h3>
        <span className={`pill ${linked ? "ok" : ""}`}>{linked ? "Connected" : "Not connected"}</span>
        <span className="dim small">{linked ? "A change is sent at once." : "Changes are sent when the ESP32 is connected."}</span>
      </header>
      {rows.length === 0 ? (
        <p className="card-empty">The list of ESP32 settings is not available yet.</p>
      ) : (
        <div className="set-rows">
          {rows.map((row) => (
            <ConfigRow key={row.def.id} row={row} schema={schema} onSet={(name, v) => editSetting(`esp.${name}`, v)} onReset={resetEspKey} />
          ))}
        </div>
      )}
      <p className="small faint note">A setting you never changed is not sent: the ESP32 keeps the default of its own firmware, whatever version it runs.</p>
      {ask ? (
        <div className="confirm">
          <p>This clears every ESP32 setting you changed and tells the board to go back to its defaults.</p>
          <div className="row-actions">
            <button
              className="primary"
              onClick={() => {
                setAsk(false);
                void resetEsp();
              }}
            >
              Reset ESP32
            </button>
            <button className="ghost" onClick={() => setAsk(false)}>
              Cancel
            </button>
          </div>
        </div>
      ) : (
        <div className="row-actions">
          <button onClick={() => setAsk(true)} title={anySet ? undefined : "Nothing is set, but the board may still hold values from an earlier run"}>
            Reset ESP32 to its defaults
          </button>
        </div>
      )}
    </section>
  );
}

/** The Settings section: the mapping, the ESP32 link (rendered from the key table), and the devices (collapsed). */
export function SettingsPanel() {
  const loaded = useStore((s) => s.settings !== null);

  // an edit that failed leaves its message in the store: it must not greet the next visit
  useEffect(() => () => void useStore.setState({ fieldErrors: {} }), []);

  return (
    <div className="panel settings-panel">
      <header className="panel-head">
        <h2>Settings</h2>
      </header>
      {loaded ? (
        <>
          <MappingCard />
          <EspLinkCard />
          <DevicesPanel />
        </>
      ) : (
        <p className="dim">Loading settings…</p>
      )}
    </div>
  );
}
