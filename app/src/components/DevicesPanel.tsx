import { useEffect, useId, useState } from "react";
import type { Settings } from "../api";
import { useStore } from "../store";
import { vidpid } from "../ui/format";
import { parseVidPid, validateSetting } from "../ui/settingsForm";
import { Icon } from "./Icon";
import { Select } from "./Select";

const AUTO = "";

/** The text of a stored USB id override for the field. */
const idText = (v: Settings["devices"]["vidpid"]): string => (v ? vidpid(v[0], v[1]) : "");

/**
 * Devices, for the few people who need them (collapsed): which COM port and which controller to use instead of the automatic
 * choice, and an override of the controller's USB id and layout for an adapter the app does not know. The port and controller
 * pickers are commands (`select_port`, `select_pad`); the override is a setting like the others.
 */
export function DevicesPanel() {
  const [open, setOpen] = useState(false);
  const bridge = useStore((s) => s.bridge);
  const devices = useStore((s) => s.settings?.devices ?? null);
  const schema = useStore((s) => s.schema);
  const selectPort = useStore((s) => s.selectPort);
  const selectPad = useStore((s) => s.selectPad);
  const editSetting = useStore((s) => s.editSetting);
  const idField = useId();

  const [text, setText] = useState(idText(devices?.vidpid ?? null));
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  useEffect(() => {
    if (!editing) {
      setText(idText(devices?.vidpid ?? null));
      setError(null);
    }
  }, [devices?.vidpid, editing]);

  const ports = bridge?.candidates.ports ?? [];
  const pads = bridge?.candidates.pads ?? [];

  const commitId = () => {
    const parsed = parseVidPid(text);
    if (!parsed.ok) return setError(parsed.error);
    const why = validateSetting("devices.vidpid", parsed.value, schema);
    if (why) return setError(why);
    setError(null);
    setEditing(false);
    if (JSON.stringify(parsed.value) !== JSON.stringify(devices?.vidpid ?? null)) editSetting("devices.vidpid", parsed.value);
  };

  return (
    <section className="card" aria-label="Devices">
      <div className="raw">
        <button type="button" className="ghost raw-toggle" aria-expanded={open} onClick={() => setOpen(!open)}>
          <span className={`chev ${open ? "open" : ""}`}>
            <Icon name="chevron" />
          </span>
          <b>Devices</b>
          <span className="dim small">&nbsp;advanced: port, controller, USB id</span>
        </button>
      </div>
      {open && devices && (
        <div className="set-rows">
          <div className="set-row">
            <div className="cfg-text">
              <b>ESP32 port</b>
              <small className="dim">Automatic uses the board it found last time, or the only one plugged in.</small>
            </div>
            <Select
              label="ESP32 port"
              value={devices.port ?? AUTO}
              placeholder="Choose automatically"
              options={[
                { value: AUTO, label: "Choose automatically" },
                ...ports.map((p) => ({ value: p.name, label: `${p.name} · ${p.description}` })),
                // a chosen port that is not plugged in stays visible, so the choice is not hidden
                ...(devices.port && !ports.some((p) => p.name === devices.port) ? [{ value: devices.port, label: `${devices.port} · not plugged in` }] : []),
              ]}
              onChange={(v) => void selectPort(v === AUTO ? null : v)}
            />
          </div>
          <div className="set-row">
            <div className="cfg-text">
              <b>Controller</b>
              <small className="dim">With several controllers, the one to read.</small>
            </div>
            <Select
              label="Controller to use"
              value={devices.pad ?? AUTO}
              placeholder="Choose automatically"
              options={[
                { value: AUTO, label: "Choose automatically" },
                ...pads.map((p) => ({ value: p.path, label: `${p.name} (${vidpid(p.vid, p.pid)})` })),
                ...(devices.pad && !pads.some((p) => p.path === devices.pad) ? [{ value: devices.pad, label: "Chosen controller · not plugged in" }] : []),
              ]}
              onChange={(v) => void selectPad(v === AUTO ? null : v)}
            />
          </div>
          <div className="set-row">
            <div className="cfg-text">
              <label htmlFor={idField}>
                <b>USB id override</b>
              </label>
              <small className="dim">For a controller or adapter the app does not know. Only this id is used, on all its interfaces. Empty: automatic.</small>
            </div>
            <div className="numfield">
              <input
                id={idField}
                type="text"
                className="mono"
                value={text}
                placeholder="VID:PID, for example 054C:0CE6"
                aria-invalid={error !== null}
                onFocus={() => setEditing(true)}
                onChange={(e) => {
                  setText(e.target.value);
                  setError(null);
                }}
                onBlur={commitId}
                onKeyDown={(e) => e.key === "Enter" && commitId()}
              />
              {error && (
                <small className="field-error" role="alert">
                  {error}
                </small>
              )}
            </div>
          </div>
          <div className="set-row">
            <div className="cfg-text">
              <b>Report layout override</b>
              <small className="dim">How to read the reports of an unknown adapter. Automatic works out the layout from the reports.</small>
            </div>
            <Select
              label="Report layout"
              value={devices.format ?? AUTO}
              placeholder="Choose automatically"
              options={[
                { value: AUTO, label: "Choose automatically" },
                { value: "dualsense", label: "DualSense" },
                { value: "ds4", label: "DualShock 4" },
              ]}
              onChange={(v) => editSetting("devices.format", v === AUTO ? null : v)}
            />
          </div>
        </div>
      )}
    </section>
  );
}
