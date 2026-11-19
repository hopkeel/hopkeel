import { useState, type Ref } from "react";
import "./codeBoxes.css";

export const CODE_LEN = 6;

/** Digits only, at most six: typing, paste and autofill all come through here. */
export const toCode = (s: string) => s.replace(/\D/g, "").slice(0, CODE_LEN);

/**
 * A six-digit code entry: one real input (paste, Backspace, autofill and screen readers work as for any field) drawn
 * as six boxes. The caret box is outlined while focused.
 */
export function CodeBoxes({
  value,
  onChange,
  label,
  disabled,
  invalid,
  autoFocus,
  describedBy,
  inputRef,
}: {
  readonly value: string;
  readonly onChange: (code: string) => void;
  readonly label: string;
  readonly disabled?: boolean;
  readonly invalid?: boolean;
  readonly autoFocus?: boolean;
  readonly describedBy?: string;
  readonly inputRef?: Ref<HTMLInputElement>;
}) {
  const [focused, setFocused] = useState(false);
  return (
    <div className="code-boxes" data-invalid={invalid || undefined}>
      <input
        ref={inputRef}
        className="code-input"
        aria-label={label}
        aria-invalid={invalid || undefined}
        aria-describedby={describedBy}
        inputMode="numeric"
        autoComplete="one-time-code"
        pattern="[0-9]*"
        spellCheck={false}
        // oxlint-disable-next-line jsx-a11y/no-autofocus -- the code is the only thing to do on this step
        autoFocus={autoFocus}
        disabled={disabled}
        value={value}
        onChange={(e) => onChange(toCode(e.target.value))}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
      />
      {Array.from({ length: CODE_LEN }, (_, i) => (
        // oxlint-disable-next-line react/no-array-index-key -- six fixed slots
        <span
          key={i}
          aria-hidden="true"
          className={`code-box${focused && i === Math.min(value.length, CODE_LEN - 1) ? " on" : ""}`}
        >
          {value[i] ?? ""}
        </span>
      ))}
    </div>
  );
}
