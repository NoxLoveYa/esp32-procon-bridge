import { useDescribedBy } from "./describe";

interface Props {
  on: boolean;
  /** The accessible name: what the switch turns on or off. */
  label: string;
  onChange: (on: boolean) => void;
  disabled?: boolean;
  title?: string;
}

/** An on/off switch: a button with `role="switch"`, so a screen reader says "on" or "off" and Space or Enter flips it. */
export function Switch({ on, label, onChange, disabled, title }: Props) {
  const describedBy = useDescribedBy();
  return <button type="button" role="switch" aria-checked={on} aria-label={label} aria-describedby={describedBy} title={title} className="switch" disabled={disabled} onClick={() => onChange(!on)} />;
}
