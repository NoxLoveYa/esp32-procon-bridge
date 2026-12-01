import { useLive, useStore } from "../store";
import { switchLabel } from "../ui/pad";
import { triggerPressed } from "../ui/padArt";
import { thresholdToPercent } from "../ui/settingsCatalog";

/** An analog trigger (0..255) with the threshold at which the Switch gets the digital ZL/ZR marked on the bar. */
export function TriggerBar({ side }: { side: "l2" | "r2" }) {
  const value = useLive((s) => s.live?.ps[side] ?? 0);
  const threshold = useStore((s) => s.settings?.mapping.trigger_threshold ?? 30);
  const active = useLive((s) => s.live !== null);
  const pressed = triggerPressed(value, threshold);
  const name = side === "l2" ? "L2" : "R2";

  return (
    <div className="trigger" data-pressed={pressed} data-idle={!active}>
      <span className="trigger-name">
        {name} <small>→ {switchLabel(side, "positional")}</small>
      </span>
      <div className="trigger-track" role="meter" aria-label={`${name} trigger`} aria-valuemin={0} aria-valuemax={255} aria-valuenow={value}>
        <div className="trigger-fill" style={{ width: `${(value / 255) * 100}%` }} />
        <div className="trigger-mark" style={{ left: `${(threshold / 255) * 100}%` }} title={`Press point ${thresholdToPercent(threshold)} % (${threshold} of 255)`} />
      </div>
      <span className="trigger-val mono">{value}</span>
    </div>
  );
}
