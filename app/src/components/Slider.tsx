import { useId, type CSSProperties } from "react";

interface Props {
  value: number;
  min: number;
  max: number;
  step: number;
  onChange: (value: number) => void;
  label: string;
  /** The text at the end of the row (default: the number). */
  format?: (value: number) => string;
  disabled?: boolean;
  /** False when the value is shown by a field next to the slider. */
  showValue?: boolean;
}

/**
 * A range input in the app's look with its value written at the end. `onChange` fires on every move; the store sends the
 * last one after its debounce, so a drag is one `set_settings`.
 */
export function Slider({ value, min, max, step, onChange, label, format, disabled, showValue = true }: Props) {
  const id = useId();
  const pct = max > min ? ((value - min) / (max - min)) * 100 : 0;
  return (
    <div className={`slider${showValue ? "" : " bare"}`}>
      <input
        id={id}
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        disabled={disabled}
        aria-label={label}
        style={{ "--fill": `${pct}%` } as CSSProperties}
        onChange={(e) => onChange(Number(e.target.value))}
      />
      {showValue && (
        <output htmlFor={id} className="slider-value mono">
          {format ? format(value) : String(value)}
        </output>
      )}
    </div>
  );
}
