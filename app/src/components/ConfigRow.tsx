import type { ConfigKeyDef } from "../api";
import { appliesText, rangeText, replyText, validateSetting, valueLabel, type EspRow } from "../ui/settingsForm";
import { NumberField } from "./NumberField";
import { Select } from "./Select";

interface Props {
  row: EspRow;
  schema: readonly ConfigKeyDef[];
  /** A new value for the key (already checked by the control). */
  onSet: (name: string, value: number) => void;
  /** Back to the firmware default: the key is unset. */
  onReset: (name: string) => void;
  disabled?: boolean;
}

/**
 * One ESP32 setting, drawn from its `ConfigKeyDef` alone: a dropdown when the key has options, a number field when it has a
 * range. Unset shows "Firmware default" (with the value the ESP32 reports, when it does): the app only sends keys the person
 * set. Under the control: what the ESP32 reports it uses, its last reply, when the change takes effect, and the reset link.
 */
export function ConfigRow({ row, schema, onSet, onReset, disabled }: Props) {
  const { def, set, reported, reply } = row;
  const isSet = set !== null;
  const placeholder = reported === null ? "Firmware default" : `Firmware default (${valueLabel(def, reported)})`;
  const differs = isSet && reported !== null && reported !== set;

  return (
    <div className="cfg-row" data-key={def.name}>
      <div className="cfg-text">
        <b>{def.label}</b>
        <small className="dim">{def.help}</small>
      </div>
      <div className="cfg-control">
        {def.options.length > 0 ? (
          <Select
            label={def.label}
            value={isSet ? String(set) : ""}
            placeholder={placeholder}
            disabled={disabled}
            options={def.options.map(([value, label]) => ({ value: String(value), label }))}
            onChange={(v) => onSet(def.name, Number(v))}
          />
        ) : (
          <NumberField
            label={def.label}
            value={set}
            placeholder={placeholder}
            integer
            disabled={disabled}
            validate={(v) => validateSetting(`esp.${def.name}`, v, schema)}
            onChange={(v) => onSet(def.name, v)}
          />
        )}
        <div className="cfg-meta">
          <span className={`pill${isSet ? " ok" : ""}`}>{isSet ? "Set" : "Firmware default"}</span>
          {isSet && reply && <span className={`pill${reply === "applied" ? " ok" : " warn"}`}>{replyText(reply)}</span>}
          {isSet && !reply && reported === null && <span className="pill">{replyText(null)}</span>}
          {reported !== null && (
            <span className={`small ${differs ? "warn-text" : "dim"}`}>
              ESP32 reports <span className={def.options.length > 0 ? "" : "mono"}>{valueLabel(def, reported)}</span>
            </span>
          )}
          <span className="spacer" />
          {isSet && (
            <button className="ghost link" disabled={disabled} onClick={() => onReset(def.name)} title="Stop sending this key: the firmware keeps its own default">
              Use firmware default
            </button>
          )}
        </div>
        <small className="faint">
          {def.options.length === 0 && `${rangeText(def)[0].toUpperCase()}${rangeText(def).slice(1)}. `}
          {appliesText(def.applies)}
        </small>
      </div>
    </div>
  );
}
