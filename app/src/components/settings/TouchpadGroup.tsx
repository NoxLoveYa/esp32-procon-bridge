import { useStore } from "../../store";
import { CURVE_NAMES } from "../../ui/settingsCatalog";
import { CURVE_KINDS, curveOfKind, type CurveKind } from "../../ui/touchCurve";
import {
  DEADZONE_MAX,
  EXPONENT_MAX,
  EXPONENT_MIN,
  MAX_DEFLECTION_MAX,
  MAX_DEFLECTION_MIN,
  RELEASE_MAX_MS,
  SENSITIVITY_SLIDER,
  SMOOTHING_MAX_MS,
  STEEPNESS_MAX,
  STEEPNESS_MIN,
  defaultTouchpad,
  sensitivityFromSlider,
  sliderFromSensitivity,
} from "../../ui/touchForm";
import { CurveEditor } from "../CurveEditor";
import { Segmented } from "../Segmented";
import { Select } from "../Select";
import { Slider } from "../Slider";
import { Switch } from "../Switch";
import { TouchDoesControl } from "./controls";
import { Row } from "./Row";
import type { GroupProps } from "./types";

const P = "mapping.touchpad";
const round2 = (v: number) => Math.round(v * 100) / 100;

/** Touchpad: what the pad does, and (when it moves a stick) its response curve with a live dot, and its sensitivity. */
export function TouchpadGroup({ show }: GroupProps) {
  const t = useStore((s) => s.settings?.mapping.touchpad ?? null);
  const editSetting = useStore((s) => s.editSetting);
  if (!t) return null;
  const set = (field: string, v: unknown) => editSetting(`${P}.${field}`, v);
  const custom = t.curve.kind === "custom";

  return (
    <>
      {show("tp-does") && (
        <Row id="tp-does" stack>
          <TouchDoesControl />
        </Row>
      )}
      {t.mode === "default" && <p className="grp-note">Choose “Moves left stick” or “Moves right stick” to set the response and sensitivity.</p>}
      {show("tp-response") && (
        <div className={`sr sr-curve${custom ? " wide" : ""}`} data-setting="tp-response">
          <div className="sr-text">
            <b className="sr-label">Response</b>
            <small className="sr-help">Finger speed → stick push. The dot is your finger now.</small>
            <Select
              label="Response curve"
              value={t.curve.kind}
              options={CURVE_KINDS.map((k) => ({ value: k.value, label: CURVE_NAMES[k.value] }))}
              onChange={(kind) => set("curve", curveOfKind(kind as CurveKind, t.curve))}
            />
          </div>
          <CurveEditor size={custom ? 200 : 168} />
        </div>
      )}
      {show("tp-sensitivity") && (
        <Row id="tp-sensitivity">
          <Slider
            label="Touchpad sensitivity"
            value={sliderFromSensitivity(t.sensitivity)}
            min={SENSITIVITY_SLIDER.min}
            max={SENSITIVITY_SLIDER.max}
            step={SENSITIVITY_SLIDER.step}
            format={() => `${t.sensitivity.toFixed(2)}×`}
            onChange={(s) => set("sensitivity", sensitivityFromSlider(s))}
          />
        </Row>
      )}
    </>
  );
}

/** Touchpad fine-tune (Advanced): the strength of the curve, the dead zone, the ceiling, smoothing, glide, mixing, inversion and the press. */
export function FineTuneGroup({ show }: GroupProps) {
  const t = useStore((s) => s.settings?.mapping.touchpad ?? null);
  const editSetting = useStore((s) => s.editSetting);
  if (!t) return null;
  const set = (field: string, v: unknown) => editSetting(`${P}.${field}`, v);

  return (
    <>
      {show("tp-strength") && (
        <Row id="tp-strength" help={t.curve.kind === "s_curve" ? "Higher is steeper: gentle at both ends, quick in the middle." : undefined}>
          {t.curve.kind === "power" && (
            <Slider label="Curve strength" value={t.curve.exponent} min={EXPONENT_MIN} max={EXPONENT_MAX} step={0.05} format={(v) => v.toFixed(2)} onChange={(v) => set("curve", { kind: "power", exponent: round2(v) })} />
          )}
          {t.curve.kind === "s_curve" && (
            <Slider label="Curve strength" value={t.curve.steepness} min={STEEPNESS_MIN} max={STEEPNESS_MAX} step={0.1} format={(v) => v.toFixed(1)} onChange={(v) => set("curve", { kind: "s_curve", steepness: round2(v) })} />
          )}
        </Row>
      )}
      {show("tp-deadzone") && (
        <Row id="tp-deadzone">
          <Slider label="Ignore slow slides" value={t.deadzone} min={0} max={DEADZONE_MAX} step={0.01} format={(v) => v.toFixed(2)} onChange={(v) => set("deadzone", round2(v))} />
        </Row>
      )}
      {show("tp-max") && (
        <Row id="tp-max">
          <Slider label="Max stick push" value={t.max_deflection} min={MAX_DEFLECTION_MIN} max={MAX_DEFLECTION_MAX} step={0.01} format={(v) => v.toFixed(2)} onChange={(v) => set("max_deflection", round2(v))} />
        </Row>
      )}
      {show("tp-smoothing") && (
        <Row id="tp-smoothing">
          <Slider label="Smoothing" value={t.smoothing_ms} min={0} max={SMOOTHING_MAX_MS} step={5} format={(v) => `${v} ms`} onChange={(v) => set("smoothing_ms", v)} />
        </Row>
      )}
      {show("tp-glide") && (
        <Row id="tp-glide">
          <Slider label="Glide after lift" value={t.release_ms} min={0} max={RELEASE_MAX_MS} step={10} format={(v) => `${v} ms`} onChange={(v) => set("release_ms", v)} />
        </Row>
      )}
      {show("tp-mix") && (
        <Row id="tp-mix">
          <Segmented
            label="Mix with the real stick"
            value={t.combine}
            options={[
              { value: "add", label: "Add" },
              { value: "max", label: "Stronger wins" },
            ]}
            onChange={(v) => set("combine", v)}
          />
        </Row>
      )}
      {show("tp-invert") && (
        <Row id="tp-invert">
          <Switch on={t.invert_y} label="Invert up/down" onChange={(on) => set("invert_y", on)} />
        </Row>
      )}
      {show("tp-press") && (
        <Row id="tp-press" help={t.click === "stick" ? "A press of the pad presses the stick it moves." : undefined}>
          <Segmented
            label="Touchpad press"
            value={t.click}
            options={[
              { value: "capture", label: "Capture", title: "The Switch's Capture button, as without a stick" },
              { value: "stick", label: "Press stick", title: "Presses the stick the touchpad moves" },
              { value: "none", label: "Nothing" },
            ]}
            onChange={(v) => set("click", v)}
          />
        </Row>
      )}
      <div className="grp-actions">
        <button type="button" onClick={() => editSetting(P, { ...defaultTouchpad(), mode: t.mode, stick: t.stick })} title="Everything on this card except what the touchpad does">
          Reset touchpad settings
        </button>
      </div>
    </>
  );
}
