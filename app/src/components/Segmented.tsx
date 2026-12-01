import { useRef, type KeyboardEvent } from "react";
import { useDescribedBy } from "./describe";

export interface SegmentOption<T extends string> {
  value: T;
  label: string;
  title?: string;
  /** False for a segment that only shows a state (it cannot be chosen): the arrow keys and clicks step over it. Default true. */
  selectable?: boolean;
}

interface Props<T extends string> {
  value: T;
  options: SegmentOption<T>[];
  onChange: (value: T) => void;
  label: string;
  disabled?: boolean;
}

/** One choice of a few, as joined buttons. A radio group: the arrow keys move the choice, Tab leaves the group. */
export function Segmented<T extends string>({ value, options, onChange, label, disabled }: Props<T>) {
  const root = useRef<HTMLDivElement>(null);
  const describedBy = useDescribedBy();

  const onKeyDown = (e: KeyboardEvent) => {
    const dir = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!dir || disabled) return;
    e.preventDefault();
    let i = options.findIndex((o) => o.value === value);
    // the next segment that can be chosen: one that only shows a state ("Custom") is stepped over
    for (let n = 0; n < options.length; n++) {
      i = (i + dir + options.length) % options.length;
      if (options[i].selectable !== false) break;
    }
    const next = options[i];
    if (next.selectable === false || next.value === value) return;
    onChange(next.value);
    requestAnimationFrame(() => root.current?.querySelector<HTMLElement>('[aria-checked="true"]')?.focus());
  };

  return (
    <div className="segmented" role="radiogroup" aria-label={label} aria-describedby={describedBy} ref={root} onKeyDown={onKeyDown}>
      {options.map((o) => (
        <button
          type="button"
          key={o.value}
          role="radio"
          aria-checked={o.value === value}
          tabIndex={o.value === value ? 0 : -1}
          title={o.title}
          disabled={disabled}
          onClick={() => o.value !== value && o.selectable !== false && onChange(o.value)}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}
