import "./passphrase.css";

/** The setup rule, in code points as the backend counts them (UTF-16 length would let some emoji through). */
export const MIN = 12;
export const length = (p: string) => [...p].length;
/** Length plus character classes; 0..4. */
export function strength(p: string) {
  const classes = [/[a-z]/, /[A-Z]/, /\d/, /[^A-Za-z0-9]/].filter((r) => r.test(p)).length;
  const n = length(p);
  return Math.min(4, (n >= MIN ? 1 : 0) + (n >= 16 ? 1 : 0) + (classes >= 3 ? 1 : 0) + (n >= 20 ? 1 : 0));
}
export const LABELS = ["Too short", "Weak", "Fair", "Good", "Strong"] as const;
const COLORS = ["var(--danger)", "var(--danger)", "var(--warning)", "var(--accent)", "var(--accent)"] as const;

/** The strength bar for a new passphrase (setup, recovery, change). */
export function StrengthMeter({ value }: { value: string }) {
  const s = strength(value);
  return (
    <div
      role="meter"
      aria-label="Passphrase strength"
      aria-valuemin={0}
      aria-valuemax={4}
      aria-valuenow={s}
      aria-valuetext={value ? LABELS[s] : "Empty"}
      className="meter"
    >
      <i style={{ transform: `scaleX(${value ? Math.max(s, 0.1) / 4 : 0})`, background: COLORS[s] }} />
    </div>
  );
}
