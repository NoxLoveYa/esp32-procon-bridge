import { useStore } from "../store";
import { CURVE_KINDS, curveOfKind, type CurveKind } from "../ui/touchCurve";
import {
  DEADZONE_MAX,
  EXPONENT_MAX,
  EXPONENT_MIN,
  MAX_DEFLECTION_MIN,
  MAX_DEFLECTION_MAX,
  RELEASE_MAX_MS,
  SENSITIVITY_SLIDER,
  SMOOTHING_MAX_MS,
  STEEPNESS_MAX,
  STEEPNESS_MIN,
  defaultTouchpad,
  sensitivityFromSlider,
  sliderFromSensitivity,
} from "../ui/touchForm";
import { CurveEditor } from "./CurveEditor";
import { Segmented } from "./Segmented";
import { SetRow as Row } from "./SetRow";
import { Slider } from "./Slider";

const P = "mapping.touchpad";
const round2 = (v: number) => Math.round(v * 100) / 100;

/**
 * Settings, "Touchpad": what the pad's touchpad does. By default its press is the Switch's Capture button and nothing else is read
 * from it. In Joystick mode a finger sliding on it drives a stick of the Switch by its speed (docs/V2-DESIGN.md section 6). Every
 * control writes `mapping.touchpad.<field>` through `editSetting`; the page checks it with the same ranges Rust does.
 */
export function TouchpadCard() {
  const t = useStore((s) => s.settings?.mapping.touchpad ?? null);
  const editSetting = useStore((s) => s.editSetting);
  if (!t) return null;
  const joystick = t.mode === "joystick";
  const set = (field: string, v: unknown) => editSetting(`${P}.${field}`, v);

  return (
    <section className="card" aria-label="Touchpad">
      <header className="card-head">
        <h3>Touchpad</h3>
        <span className="dim small">Applies at once, while you play.</span>
      </header>
      <div className="set-rows">
        <Row
          title="Mode"
          hint={
            joystick
              ? "Sliding a finger on the touchpad moves a stick, by how fast you slide."
              : "The touchpad press is the Switch's Capture button. Nothing else is read from the touchpad."
          }
        >
          <Segmented
            label="Touchpad mode"
            value={t.mode}
            options={[
              { value: "default", label: "Capture button" },
              { value: "joystick", label: "Joystick" },
            ]}
            onChange={(v) => set("mode", v)}
          />
        </Row>
        {joystick && (
          <>
            <Row title="Stick" hint="The Switch stick the touchpad moves. The other stick is not touched.">
              <Segmented
                label="Stick the touchpad moves"
                value={t.stick}
                options={[
                  { value: "left", label: "Left" },
                  { value: "right", label: "Right" },
                ]}
                onChange={(v) => set("stick", v)}
              />
            </Row>
            <Row title="Response curve" hint="How finger speed becomes stick deflection. The dot on the plot is your finger now.">
              <Segmented
                label="Response curve"
                value={t.curve.kind}
                options={CURVE_KINDS}
                onChange={(kind: CurveKind) => set("curve", curveOfKind(kind, t.curve))}
              />
              {t.curve.kind === "power" && (
                <Slider
                  label="Power curve exponent"
                  value={t.curve.exponent}
                  min={EXPONENT_MIN}
                  max={EXPONENT_MAX}
                  step={0.05}
                  format={(v) => `${v.toFixed(2)}`}
                  onChange={(v) => set("curve", { kind: "power", exponent: round2(v) })}
                />
              )}
              {t.curve.kind === "s_curve" && (
                <Slider
                  label="S-curve steepness"
                  value={t.curve.steepness}
                  min={STEEPNESS_MIN}
                  max={STEEPNESS_MAX}
                  step={0.1}
                  format={(v) => `${v.toFixed(1)}`}
                  onChange={(v) => set("curve", { kind: "s_curve", steepness: round2(v) })}
                />
              )}
              {t.curve.kind === "power" && <small className="faint">Above 1 the stick starts gently and gets quick; below 1 it reacts at once and flattens.</small>}
              {t.curve.kind === "s_curve" && <small className="faint">Gentle at both ends, quick in the middle. Higher is steeper.</small>}
              <CurveEditor />
            </Row>
            <Row title="Sensitivity" hint="How fast you must slide for full deflection. At 1.00 that is a swipe across the pad in about 0.65 s.">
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
            <Row title="Deadzone" hint="Speeds below this are ignored, so a resting finger does not drift. Shown as the shaded band.">
              <Slider
                label="Touchpad deadzone"
                value={t.deadzone}
                min={0}
                max={DEADZONE_MAX}
                step={0.01}
                format={(v) => v.toFixed(2)}
                onChange={(v) => set("deadzone", round2(v))}
              />
            </Row>
            <Row title="Max deflection" hint="The farthest the touchpad can push the stick. 1.00 is the edge of the stick's range.">
              <Slider
                label="Touchpad max deflection"
                value={t.max_deflection}
                min={MAX_DEFLECTION_MIN}
                max={MAX_DEFLECTION_MAX}
                step={0.01}
                format={(v) => v.toFixed(2)}
                onChange={(v) => set("max_deflection", round2(v))}
              />
            </Row>
            <Row title="Smoothing" hint="Averages the finger's speed over this time: higher is steadier and slower to react. 0 is off.">
              <Slider
                label="Touchpad smoothing"
                value={t.smoothing_ms}
                min={0}
                max={SMOOTHING_MAX_MS}
                step={5}
                format={(v) => `${v} ms`}
                onChange={(v) => set("smoothing_ms", v)}
              />
            </Row>
            <Row title="Release" hint="When the finger lifts, the stick eases back to the centre over about this time. 0 stops it at once; 300 ms or more glides.">
              <Slider
                label="Touchpad release"
                value={t.release_ms}
                min={0}
                max={RELEASE_MAX_MS}
                step={10}
                format={(v) => `${v} ms`}
                onChange={(v) => set("release_ms", v)}
              />
            </Row>
            <Row title="Combine with the stick" hint="Add: the touchpad and the physical stick add up, kept inside the circle. Max: whichever is pushed harder.">
              <Segmented
                label="Combine with the physical stick"
                value={t.combine}
                options={[
                  { value: "add", label: "Add" },
                  { value: "max", label: "Max" },
                ]}
                onChange={(v) => set("combine", v)}
              />
            </Row>
            <Row title="Invert Y" hint="Sliding up moves the stick down, and the other way round.">
              <button type="button" role="switch" aria-checked={t.invert_y} aria-label="Invert Y" className="switch" onClick={() => set("invert_y", !t.invert_y)} />
            </Row>
            <Row title="Touchpad press" hint="Capture is the Switch's Capture button, as without joystick mode. Stick press presses the stick the touchpad moves.">
              <Segmented
                label="Touchpad press"
                value={t.click}
                options={[
                  { value: "capture", label: "Capture" },
                  { value: "stick", label: "Stick press" },
                  { value: "none", label: "Nothing" },
                ]}
                onChange={(v) => set("click", v)}
              />
            </Row>
          </>
        )}
      </div>
      {joystick && (
        <div className="row-actions">
          <button type="button" onClick={() => editSetting(P, { ...defaultTouchpad(), mode: t.mode, stick: t.stick })} title="Everything on this card except the mode and the stick">
            Reset touchpad settings
          </button>
        </div>
      )}
    </section>
  );
}
