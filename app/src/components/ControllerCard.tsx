import { useStore } from "../store";
import { busName, layoutName, vidpid } from "../ui/format";
import { Icon } from "./Icon";
import { Select } from "./Select";

/** The controller the bridge reads: name, USB id, bus, IMU calibration, rumble, and the hint when something is off. */
export function ControllerCard() {
  const bridge = useStore((s) => s.bridge);
  const chosen = useStore((s) => s.settings?.devices.pad ?? null);
  const selectPad = useStore((s) => s.selectPad);
  if (!bridge) return null;
  const c = bridge.controller;
  const pads = bridge.candidates.pads;

  return (
    <section className="card" aria-label="Controller" data-ok={c !== null}>
      <header className="card-head">
        <Icon name="gamepad" size={16} />
        <h3>Controller</h3>
        <span className={`pill ${c ? "ok" : bridge.running ? "warn" : ""}`}>{c ? "Connected" : bridge.running ? "Not found" : "Not open"}</span>
      </header>
      {c ? (
        <dl className="kv">
          <dt>Name</dt>
          <dd>{c.name}</dd>
          <dt>USB id</dt>
          <dd className="mono">{vidpid(c.vid, c.pid)}</dd>
          <dt>Connection</dt>
          <dd>
            {busName(c.bus)} · {layoutName(c.layout)}
          </dd>
          <dt>IMU calibration</dt>
          <dd>{c.calibration === "device" ? "From the controller" : "Nominal scales"}</dd>
          <dt>Rumble</dt>
          <dd>{c.rumble ? "Yes" : "No"}{!c.rumble && c.vid === 0x1b1c ? " (the receiver has no motors)" : ""}</dd>
        </dl>
      ) : (
        <p className="card-empty">{bridge.running ? "No controller is open." : "The bridge is stopped, so no controller is open."}</p>
      )}
      {bridge.controller_hint && <p className="hint">{bridge.controller_hint}</p>}
      {pads.length > 1 && (
        <div className="card-pick">
          <Select
            label="Controller to use"
            value={chosen ?? pads[0].path}
            options={pads.map((p) => ({ value: p.path, label: `${p.name} (${vidpid(p.vid, p.pid)})` }))}
            onChange={(path) => void selectPad(path)}
          />
        </div>
      )}
    </section>
  );
}
