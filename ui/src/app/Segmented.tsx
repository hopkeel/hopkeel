import { useRef, type KeyboardEvent } from "react";
import { Icon, type IconName } from "./icons";

const STEP: Readonly<Partial<Record<string, number>>> = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 };

/** Where a roving-focus key moves from `at` in `n` items (A-03): arrows wrap, Home and End go to the ends; null for
 * any other key. */
export function rovingTo(key: string, at: number, n: number): number | null {
  if (n === 0) return null;
  const step = STEP[key];
  if (step !== undefined) return (at + step + n) % n;
  if (key === "Home") return 0;
  if (key === "End") return n - 1;
  return null;
}

export type SegOption<T extends string> = Readonly<{
  value: T;
  label: string;
  /** Icon-only segment: `label` is its accessible name and tooltip. */
  icon?: IconName;
}>;

/** A segmented control: one choice of a few, in a row. `radio` is a radiogroup (a form value): the arrow keys, Home
 * and End move the choice and the focus together. `pressed` is a group of toggle buttons (a view switch): they move
 * the focus only, and Enter or Space presses. Either way one Tab stop, the chosen segment (A-03). */
export function Segmented<T extends string>({
  mode,
  options,
  value,
  onChange,
  disabled,
  className,
  ...aria
}: Readonly<{
  mode: "radio" | "pressed";
  options: readonly SegOption<T>[];
  /** Undefined: nothing chosen yet (the first segment takes the Tab stop). */
  value: T | undefined;
  onChange: (v: T) => void;
  disabled?: boolean;
  className?: string;
  "aria-label"?: string;
  "aria-labelledby"?: string;
}>) {
  const box = useRef<HTMLDivElement>(null);
  const stop = options.some((o) => o.value === value) ? value : options[0]?.value;
  const onKeyDown = (e: KeyboardEvent, at: number) => {
    const to = rovingTo(e.key, at, options.length);
    const next = to === null ? undefined : options[to];
    if (!next) return;
    e.preventDefault();
    if (mode === "radio") onChange(next.value);
    box.current?.querySelectorAll<HTMLElement>("button")[to ?? 0]?.focus();
  };
  return (
    <div
      ref={box}
      className={className ? `seg ${className}` : "seg"}
      role={mode === "radio" ? "radiogroup" : "group"}
      {...aria}
    >
      {options.map((o, i) => {
        const on = o.value === value;
        return (
          <button
            key={o.value}
            type="button"
            role={mode === "radio" ? "radio" : undefined}
            aria-checked={mode === "radio" ? on : undefined}
            aria-pressed={mode === "pressed" ? on : undefined}
            aria-label={o.icon ? o.label : undefined}
            title={o.icon ? o.label : undefined}
            className={o.icon ? "ibtn" : undefined}
            tabIndex={o.value === stop ? 0 : -1}
            disabled={disabled}
            onClick={() => onChange(o.value)}
            onKeyDown={(e) => onKeyDown(e, i)}
          >
            {o.icon ? <Icon name={o.icon} size={14} /> : o.label}
          </button>
        );
      })}
    </div>
  );
}
