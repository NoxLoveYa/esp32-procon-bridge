import { useStore } from "../../store";
import { DEADZONE_STEP, DEADZONE_TOP, THRESHOLD_MAX, THRESHOLD_MIN } from "../../ui/settingsForm";
import { TOUCH_DOES_LABELS, thresholdToPercent, touchDoes, touchDoesEdits, type TouchDoes } from "../../ui/settingsCatalog";
import { Segmented } from "../Segmented";
import { Slider } from "../Slider";
import { Switch } from "../Switch";

/**
 * The controls the settings drawer and the quick settings of the live view share, each wired to the store the same way: a change is an
 * `editSetting` (checked first, sent once after the debounce). One place keeps the two views from drifting apart.
 */

export function LayoutControl() {
  const layout = useStore((s) => s.settings?.mapping.layout ?? "positional");
  const ready = useStore((s) => s.settings !== null);
  const editSetting = useStore((s) => s.editSetting);
  return (
    <Segmented
      label="Face buttons"
      value={layout}
      disabled={!ready}
      options={[
        { value: "positional", label: "By position", title: "Cross is B, Circle is A, Square is Y, Triangle is X: each button keeps its place on the pad" },
        { value: "label", label: "By letter", title: "Cross is A, Circle is B, Square is X, Triangle is Y: each button keeps its letter" },
      ]}
      onChange={(v) => editSetting("mapping.layout", v)}
    />
  );
}

export function DeadzoneControl() {
  const value = useStore((s) => s.settings?.mapping.deadzone ?? 0);
  const ready = useStore((s) => s.settings !== null);
  const editSetting = useStore((s) => s.editSetting);
  return (
    <Slider label="Stick dead zone" value={value} min={0} max={DEADZONE_TOP} step={DEADZONE_STEP} disabled={!ready} format={(v) => v.toFixed(2)} onChange={(v) => editSetting("mapping.deadzone", Math.round(v * 100) / 100)} />
  );
}

/** The press point is stored as the HID byte 1..255; the slider runs over that byte and only the text shows % of the pull (the byte is in the tooltip). */
export function ThresholdControl() {
  const raw = useStore((s) => s.settings?.mapping.trigger_threshold ?? 30);
  const ready = useStore((s) => s.settings !== null);
  const editSetting = useStore((s) => s.editSetting);
  return (
    <div title={`${raw} of 255`}>
      <Slider label="Trigger press point" value={raw} min={THRESHOLD_MIN} max={THRESHOLD_MAX} step={1} disabled={!ready} format={(v) => `${thresholdToPercent(v)} %`} onChange={(v) => editSetting("mapping.trigger_threshold", v)} />
    </div>
  );
}

/** The Omega receiver has no motors: there is nothing to vibrate, so the switch is off and disabled. */
export function useNoMotors(): boolean {
  return useStore((s) => s.bridge?.controller?.vid === 0x1b1c);
}

export function RumbleControl() {
  const rumble = useStore((s) => s.settings?.mapping.rumble ?? true);
  const noMotors = useNoMotors();
  const editSetting = useStore((s) => s.editSetting);
  return <Switch on={noMotors ? false : rumble} label="Vibration" disabled={noMotors} title={noMotors ? "This receiver has no motors" : undefined} onChange={(on) => editSetting("mapping.rumble", on)} />;
}

const SHORT: Record<TouchDoes, string> = { capture: "Capture", left: "Left stick", right: "Right stick" };

/** The one "Touchpad does" choice: Capture button, or a stick (the mode and the stick are two settings; this writes both). */
export function TouchDoesControl({ short }: { short?: boolean }) {
  const t = useStore((s) => s.settings?.mapping.touchpad ?? null);
  const editSetting = useStore((s) => s.editSetting);
  const labels = short ? SHORT : TOUCH_DOES_LABELS;
  return (
    <Segmented
      label="Touchpad does"
      value={t ? touchDoes(t) : "capture"}
      disabled={!t}
      options={(["capture", "left", "right"] as const).map((v) => ({ value: v, label: labels[v], title: TOUCH_DOES_LABELS[v] }))}
      onChange={(v) => touchDoesEdits(v).forEach(([path, value]) => editSetting(path, value))}
    />
  );
}
