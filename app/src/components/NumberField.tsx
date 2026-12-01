import { useEffect, useId, useRef, useState } from "react";
import { parseNumberText } from "../ui/settingsForm";
import { useDescribedBy } from "./describe";

interface Props {
  /** The stored value; null when nothing is set (the field is empty and shows the placeholder). */
  value: number | null;
  /** Called with a value that parsed and passed `validate`. */
  onChange: (value: number) => void;
  /** The sentence of what is wrong with a parsed value, or null. */
  validate: (value: number) => string | null;
  integer?: boolean;
  label: string;
  placeholder?: string;
  /** The unit after the field ("ms"). */
  unit?: string;
  disabled?: boolean;
  /** A narrow field, for a value of a few digits. */
  short?: boolean;
}

/**
 * A number typed as text. Every keystroke is parsed and checked, and a bad text shows its sentence under the field. A good value goes
 * up when the person is done: on Enter, on leaving the field, or when the field goes away while it holds one. Sending on every keystroke
 * would send 1 on the way to 12. A text that was not changed sends nothing (a field that shows the board's default does not set it by
 * being passed through). Leaving the field with a bad text puts the stored value back.
 */
export function NumberField({ value, onChange, validate, integer = false, label, placeholder, unit, disabled, short }: Props) {
  const errorId = useId();
  const describedBy = useDescribedBy();
  const [text, setText] = useState(value === null ? "" : String(value));
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  /** A parsed, valid value the person typed that has not gone up yet. */
  const pending = useRef<number | null>(null);
  const send = useRef(onChange);
  send.current = onChange;

  // a value that changed elsewhere (a reset, Rust's answer) shows, unless the person is typing
  useEffect(() => {
    if (!editing) {
      setText(value === null ? "" : String(value));
      setError(null);
    }
  }, [value, editing]);

  const commit = () => {
    const v = pending.current;
    pending.current = null;
    if (v !== null) send.current(v);
  };
  // a field that goes away with a good value in it (the drawer closes, a group folds) does not lose it
  useEffect(() => commit, []);

  const edit = (next: string) => {
    setText(next);
    pending.current = null;
    const parsed = parseNumberText(next, integer);
    if (!parsed.ok) return setError(parsed.error);
    const why = validate(parsed.value);
    setError(why);
    if (!why && parsed.value !== value) pending.current = parsed.value;
  };

  return (
    <div className={`numfield${short ? " short" : ""}`}>
      <div className="numfield-row">
        <input
          type="text"
          inputMode={integer ? "numeric" : "decimal"}
          value={text}
          placeholder={placeholder}
          disabled={disabled}
          aria-label={label}
          aria-invalid={error !== null}
          aria-describedby={[error ? errorId : undefined, describedBy].filter(Boolean).join(" ") || undefined}
          onFocus={() => setEditing(true)}
          onChange={(e) => edit(e.target.value)}
          onBlur={() => {
            setEditing(false);
            commit();
            if (error) {
              setText(value === null ? "" : String(value));
              setError(null);
            }
          }}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
        />
        {unit && <span className="dim small">{unit}</span>}
      </div>
      {error && (
        <small id={errorId} className="field-error" role="alert">
          {error}
        </small>
      )}
    </div>
  );
}
