/** A property row with a switch at the end of its control column; clicking anywhere on the row flips it. The label wraps beside the switch. */
export function ToggleRow({ label, hint, on, onChange, disabled }: { label: string; hint?: string; on: boolean; onChange: (on: boolean) => void; disabled?: boolean }) {
  return (
    <label className="prop bool">
      <span className="pf-label">{label}</span>
      <button type="button" role="switch" aria-checked={on} aria-label={label} className="switch" disabled={disabled} onClick={() => onChange(!on)} />
      {hint && <small className="pf-hint">{hint}</small>}
    </label>
  );
}
