import { useEffect, useId, useState } from "react";
import { parseNumberText } from "../ui/settingsForm";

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
 * A number typed as text. Every keystroke is parsed and checked; a good value goes up at once, a bad one stays in the field
 * with its sentence under it and nothing is sent. Leaving the field with a bad text puts the stored value back.
 */
export function NumberField({ value, onChange, validate, integer = false, label, placeholder, unit, disabled, short }: Props) {
  const errorId = useId();
  const [text, setText] = useState(value === null ? "" : String(value));
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);

  // a value that changed elsewhere (a reset, Rust's answer) shows, unless the person is typing
  useEffect(() => {
    if (!editing) {
      setText(value === null ? "" : String(value));
      setError(null);
    }
  }, [value, editing]);

  const edit = (next: string) => {
    setText(next);
    const parsed = parseNumberText(next, integer);
    if (!parsed.ok) return setError(parsed.error);
    const why = validate(parsed.value);
    setError(why);
    if (!why) onChange(parsed.value);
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
          aria-describedby={error ? errorId : undefined}
          onFocus={() => setEditing(true)}
          onChange={(e) => edit(e.target.value)}
          onBlur={() => {
            setEditing(false);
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
