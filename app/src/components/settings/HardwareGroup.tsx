import { useEffect, useId, useState } from "react";
import type { Settings } from "../../api";
import { selectBoards, useStore } from "../../store";
import { boardSourceText, chipFacts, detectLine, flashBusy } from "../../ui/flash";
import { vidpid } from "../../ui/format";
import { parseVidPid, validateSetting } from "../../ui/settingsForm";
import { useDescribedBy } from "../describe";
import { Icon } from "../Icon";
import { ImuBars } from "../ImuBars";
import { RawReport } from "../RawReport";
import { Select } from "../Select";
import { Row } from "./Row";
import type { GroupProps } from "./types";

const AUTO = "";

/** The text of a stored USB id override for the field. */
const idText = (v: Settings["devices"]["vidpid"]): string => (v ? vidpid(v[0], v[1]) : "");

/** A USB id typed as text: checked when the field is left or Enter is pressed, and only a good value (or an empty field, "automatic") is sent. */
function VidPidField() {
  const devices = useStore((s) => s.settings?.devices ?? null);
  const schema = useStore((s) => s.schema);
  const editSetting = useStore((s) => s.editSetting);
  const field = useId();
  const describedBy = useDescribedBy();
  const [text, setText] = useState(idText(devices?.vidpid ?? null));
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  useEffect(() => {
    if (!editing) {
      setText(idText(devices?.vidpid ?? null));
      setError(null);
    }
  }, [devices?.vidpid, editing]);

  const commit = () => {
    const parsed = parseVidPid(text);
    if (!parsed.ok) return setError(parsed.error);
    const why = validateSetting("devices.vidpid", parsed.value, schema);
    if (why) return setError(why);
    setError(null);
    setEditing(false);
    if (JSON.stringify(parsed.value) !== JSON.stringify(devices?.vidpid ?? null)) editSetting("devices.vidpid", parsed.value);
  };

  return (
    <div className="numfield">
      <input
        id={field}
        type="text"
        className="mono"
        aria-label="USB id override"
        value={text}
        placeholder="VID:PID, e.g. 054C:0CE6"
        aria-invalid={error !== null}
        aria-describedby={[error ? `${field}-err` : undefined, describedBy].filter(Boolean).join(" ") || undefined}
        onFocus={() => setEditing(true)}
        onChange={(e) => {
          setText(e.target.value);
          setError(null);
        }}
        onBlur={commit}
        onKeyDown={(e) => e.key === "Enter" && commit()}
      />
      {error && (
        <small id={`${field}-err`} className="field-error" role="alert">
          {error}
        </small>
      )}
    </div>
  );
}

/** The board: which one the app works with and where that came from, the override list, and "Detect board" (it asks first while streaming). */
function BoardField() {
  const bridge = useStore((s) => s.bridge);
  const flash = useStore((s) => s.flash);
  const options = useStore(selectBoards);
  const override = useStore((s) => s.settings?.devices.board ?? null);
  const selectBoard = useStore((s) => s.selectBoard);
  const detectBoard = useStore((s) => s.detectBoard);
  const [ask, setAsk] = useState(false);
  if (!bridge) return null;
  const busy = flashBusy(flash, bridge.phase);
  const board = bridge.board;
  const detecting = bridge.phase === "detecting";
  const line = detectLine(bridge.detect);
  const facts = chipFacts(bridge.detect);
  const noPort = bridge.candidates.ports.length === 0;
  const legacy = bridge.esp?.protocol === 1;

  return (
    <div className="board-field">
      <Select
        label="Board type"
        value={override ?? ""}
        placeholder="Automatic"
        disabled={busy}
        options={[{ value: "", label: "Automatic" }, ...options.map((b) => ({ value: b.id, label: `${b.name}${b.status === "experimental" ? " (experimental)" : ""}` }))]}
        onChange={(v) => void selectBoard(v === "" ? null : v)}
      />
      <small className="dim" data-testid="board-now">
        {board ? `Now: ${board.name} · ${boardSourceText(board, legacy)}` : bridge.detect.status === "unsupported" ? "Now: none, this chip cannot run the bridge" : "Now: not known yet"}
      </small>
      {facts && <small className="dim">Chip read: {facts}</small>}
      {line && (
        <p className={`hint ${line.tone}`} role={line.tone === "error" ? "alert" : "status"}>
          {line.tone === "error" && <b>Not supported. </b>}
          {line.text}
        </p>
      )}
      {override && <small className="faint">A board you choose is still checked against the chip before anything is written.</small>}
      {ask ? (
        <div className="confirm" role="alertdialog" aria-label="Confirm detect board">
          <p>
            <b>Read the chip now?</b> The ESP32 restarts twice and the Switch link drops for a few seconds.
          </p>
          <div className="row-actions">
            <button
              type="button"
              className="primary"
              onClick={() => {
                setAsk(false);
                void detectBoard();
              }}
            >
              Detect board
            </button>
            <button type="button" className="ghost" onClick={() => setAsk(false)}>
              Cancel
            </button>
          </div>
        </div>
      ) : (
        <div className="row-actions">
          <button type="button" disabled={busy || noPort} title={noPort ? "No ESP32 found: plug in the board" : "Reads the chip with the ROM bootloader; the ESP32 restarts"} onClick={() => (bridge.phase === "streaming" ? setAsk(true) : void detectBoard())}>
            {detecting ? "Reading the chip…" : "Detect board"}
          </button>
        </div>
      )}
    </div>
  );
}

/** The raw report of the controller and the motion sensor values: for an adapter the app does not know yet. */
function Diagnostics() {
  const [motion, setMotion] = useState(false);
  return (
    <div className="diag">
      <RawReport />
      <div className="raw">
        <button type="button" className="ghost raw-toggle" aria-expanded={motion} onClick={() => setMotion(!motion)}>
          <span className={`chev ${motion ? "open" : ""}`}>
            <Icon name="chevron" />
          </span>
          Motion sensor values
        </button>
        {motion && (
          <div className="raw-body">
            <ImuBars />
          </div>
        )}
      </div>
    </div>
  );
}

/** Hardware (Advanced): only needed when the automatic choice picks the wrong thing. Port, controller, USB id, report format, board type, diagnostics. */
export function HardwareGroup({ show }: GroupProps) {
  const bridge = useStore((s) => s.bridge);
  const devices = useStore((s) => s.settings?.devices ?? null);
  const selectPort = useStore((s) => s.selectPort);
  const selectPad = useStore((s) => s.selectPad);
  const editSetting = useStore((s) => s.editSetting);
  if (!devices) return null;
  const ports = bridge?.candidates.ports ?? [];
  const pads = bridge?.candidates.pads ?? [];

  return (
    <>
      {show("port") && (
        <Row id="port">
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
        </Row>
      )}
      {show("pad") && (
        <Row id="pad">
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
        </Row>
      )}
      {show("vidpid") && (
        <Row id="vidpid">
          <VidPidField />
        </Row>
      )}
      {show("format") && (
        <Row id="format">
          <Select
            label="Report format"
            value={devices.format ?? AUTO}
            placeholder="Choose automatically"
            options={[
              { value: AUTO, label: "Choose automatically" },
              { value: "dualsense", label: "DualSense" },
              { value: "ds4", label: "DualShock 4" },
            ]}
            onChange={(v) => editSetting("devices.format", v === AUTO ? null : v)}
          />
        </Row>
      )}
      {show("board") && (
        <Row id="board" stack>
          <BoardField />
        </Row>
      )}
      {show("diagnostics") && (
        <Row id="diagnostics" stack>
          <Diagnostics />
        </Row>
      )}
    </>
  );
}
