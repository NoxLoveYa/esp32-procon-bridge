import { useState } from "react";
import type { ConfigKeyDef } from "../../api";
import { useStore } from "../../store";
import {
  ESP_LABELS,
  PRESETS,
  connectionStatus,
  effectiveValues,
  optionLabel,
  profileEdits,
  profileLabel,
  profileOf,
  profileText,
  setKeys,
  sniffChoices,
  type EspKey,
  type PresetId,
} from "../../ui/profile";
import { validateSetting } from "../../ui/settingsForm";
import { Icon } from "../Icon";
import { NumberField } from "../NumberField";
import { Segmented } from "../Segmented";
import { Select } from "../Select";
import { Row } from "./Row";
import type { GroupProps } from "./types";

const PLAIN: readonly string[] = ["gap", "mode", "gyro", "sniff"];

/** What the three power-saving choices do, in the words of the group: Auto is the board's default since firmware 0.5.1. */
const SNIFF_HELP =
  "Off: lowest latency. Auto: saves power only when the Switch needs the air time (Bluetooth headphones, more controllers). On: always saves power and adds delay. Applies at the next connection.";

/**
 * Under the control of a board key: "board default" while nobody set it (the value above is the one in force), or the "Use board
 * default" link while it is set, which takes the key out of the settings so the board's own default applies again.
 */
function BoardDefault({ name, label, isSet }: { name: string; label: string; isSet: boolean }) {
  const resetEspKey = useStore((s) => s.resetEspKey);
  return isSet ? (
    <button type="button" className="ghost link board-default" aria-label={`Use board default for ${label}`} onClick={() => resetEspKey(name)}>
      Use board default
    </button>
  ) : (
    <small className="dim board-default">board default</small>
  );
}

/**
 * A value of a key the firmware added later, drawn from its `ConfigKeyDef` alone: a dropdown when the key has options, a number field
 * when it has a range. Unset shows the board's default as the placeholder: only keys the person set are sent.
 */
function GenericField({ def, set, reported }: { def: ConfigKeyDef; set: number | null; reported: number | null }) {
  const schema = useStore((s) => s.schema);
  const editSetting = useStore((s) => s.editSetting);
  const placeholder = reported === null ? "Board default" : `Board default (${optionLabel(def, reported)})`;
  return (
    <>
      {def.options.length > 0 ? (
        <Select label={def.label} value={set === null ? "" : String(set)} placeholder={placeholder} options={def.options.map(([value, label]) => ({ value: String(value), label }))} onChange={(v) => editSetting(`esp.${def.name}`, Number(v))} />
      ) : (
        <NumberField label={def.label} value={set} placeholder={placeholder} integer validate={(v) => validateSetting(`esp.${def.name}`, v, schema)} onChange={(v) => editSetting(`esp.${def.name}`, v)} />
      )}
      {set !== null && <BoardDefault name={def.name} label={def.label} isSet />}
    </>
  );
}

/**
 * Connection (Advanced): how the ESP32 board talks to the Switch. A profile sits over the four values: Lowest latency (nothing set, the
 * board's own defaults), Battery saver (only power saving set), or Custom when any other key is set. Each value shows the one in force
 * and says whether it is the board's default or was set (with "Use board default" to take it back). One line says what the board did.
 */
export function ConnectionGroup({ show }: GroupProps) {
  const settings = useStore((s) => s.settings);
  const schema = useStore((s) => s.schema);
  const config = useStore((s) => s.bridge?.config);
  const linked = useStore((s) => s.bridge?.esp?.status != null);
  const editSetting = useStore((s) => s.editSetting);
  const resetEsp = useStore((s) => s.resetEsp);
  const [ask, setAsk] = useState(false);
  if (!settings) return null;
  if (schema.length === 0) return <p className="grp-note">The list of board settings is not available yet.</p>;

  const eff = effectiveValues(settings.esp, config);
  const profile = profileOf(settings.esp, config, linked);
  const status = connectionStatus(schema, settings.esp, config, linked);
  const def = (k: EspKey) => schema.find((d) => d.name === k);
  const set = (k: string) => settings.esp[k] ?? null;
  const isSet = (k: string) => settings.esp[k] !== undefined;
  const reported = (k: string) => config?.find((c) => c.key === k)?.reported ?? null;
  const anySet = setKeys(settings.esp).length > 0;
  const gap = def("gap");
  const mode = def("mode");
  const gyro = def("gyro");
  const sniff = def("sniff");
  const select = (d: ConfigKeyDef, k: EspKey) => (
    <>
      <Select
        label={ESP_LABELS[k]}
        value={String(eff[k])}
        options={d.options.map(([value]) => ({ value: String(value), label: optionLabel(d, value) }))}
        onChange={(v) => editSetting(`esp.${k}`, Number(v))}
      />
      <BoardDefault name={k} label={ESP_LABELS[k]} isSet={isSet(k)} />
    </>
  );
  const presetLabel = (id: PresetId) => (profile.id === id ? profileText(profile) : profileLabel(id));
  const help =
    profile.id === "custom"
      ? "Your own mix: a value that says “Use board default” below is one you set."
      : `${PRESETS[profile.id].help}${profile.assumed ? " Assumed: the board has not reported its own values yet." : ""}`;

  return (
    <>
      {show("profile") && (
        <Row id="profile" stack help={help}>
          <Segmented
            label="Connection profile"
            value={profile.id}
            options={[
              { value: "lowest" as const, label: presetLabel("lowest") },
              { value: "battery" as const, label: presetLabel("battery") },
              // Custom is a result, never a choice: it shows while it is the case, and the arrow keys step over it
              ...(profile.id === "custom" ? [{ value: "custom" as const, label: profileLabel("custom"), selectable: false }] : []),
            ]}
            onChange={(v) => v !== "custom" && profileEdits(v as PresetId).forEach(([path, value]) => editSetting(path, value))}
          />
        </Row>
      )}
      {show("gap") && gap && (
        <Row id="gap">
          <NumberField label={ESP_LABELS.gap} value={eff.gap} unit="ms" integer short validate={(v) => validateSetting("esp.gap", v, schema)} onChange={(v) => editSetting("esp.gap", v)} />
          <BoardDefault name="gap" label={ESP_LABELS.gap} isSet={isSet("gap")} />
        </Row>
      )}
      {show("mode") && mode && <Row id="mode">{select(mode, "mode")}</Row>}
      {show("gyro") && gyro && <Row id="gyro">{select(gyro, "gyro")}</Row>}
      {show("sniff") && sniff && (
        <Row id="sniff" help={SNIFF_HELP}>
          <Segmented label={ESP_LABELS.sniff} value={String(eff.sniff)} options={sniffChoices(sniff)} onChange={(v) => editSetting("esp.sniff", Number(v))} />
          <BoardDefault name="sniff" label={ESP_LABELS.sniff} isSet={isSet("sniff")} />
        </Row>
      )}
      {schema
        .filter((d) => !PLAIN.includes(d.name) && show(`esp:${d.name}`))
        .map((d) => (
          <Row key={d.id} id={`esp:${d.name}`} label={d.label} help={d.help}>
            <GenericField def={d} set={set(d.name)} reported={reported(d.name)} />
          </Row>
        ))}
      {(show("profile") || PLAIN.some((k) => show(k))) && (
        <p className={`conn-status ${status.tone}`} role="status">
          {status.tone === "ok" && <Icon name="check" size={13} />}
          {status.tone === "warn" && <Icon name="warn" size={13} />}
          <span>{status.text}</span>
        </p>
      )}
      {show("reset-board") && (
        <Row id="reset-board" stack>
          {ask ? (
            <div className="confirm" role="alertdialog" aria-label="Confirm reset the board">
              <p>This clears every board setting you changed and tells the board to go back to its own defaults.</p>
              <div className="row-actions">
                <button
                  type="button"
                  className="primary"
                  onClick={() => {
                    setAsk(false);
                    void resetEsp();
                  }}
                >
                  Reset the board
                </button>
                <button type="button" className="ghost" onClick={() => setAsk(false)}>
                  Cancel
                </button>
              </div>
            </div>
          ) : (
            <div className="row-actions">
              <button type="button" onClick={() => setAsk(true)} title={anySet ? undefined : "Nothing is set, but the board may still hold values from an earlier run"}>
                Reset the board…
              </button>
            </div>
          )}
        </Row>
      )}
    </>
  );
}
