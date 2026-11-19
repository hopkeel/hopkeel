import { useEffect, useRef, useState } from "react";
import { Icon } from "./icons";

type Props = {
  name: string;
  /** "key", "identity": names the button ("Rename key ops-2024") and the input ("Key name"). */
  kind: string;
  /** Resolves null on success, else the error to show. */
  onSave: (next: string) => Promise<string | null>;
};

/** Rename in place (A-08, P71): the name is the control. Enter saves, Esc cancels, blur saves a changed valid name. */
export function InlineRename({ name, kind, onSave }: Props) {
  const [draft, setDraft] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  // Enter then blur while the save is pending must not save twice.
  const busy = useRef(false);
  const btn = useRef<HTMLButtonElement>(null);
  // After Enter or Esc focus returns to the name; after a blur only if focus went nowhere (never steal it back).
  const refocus = useRef<"always" | "if-lost" | null>(null);
  useEffect(() => {
    if (draft !== null || !refocus.current) return;
    const lost = document.activeElement === null || document.activeElement === document.body;
    if (refocus.current === "always" || lost) btn.current?.focus();
    refocus.current = null;
  }, [draft]);
  const stop = (focus: "always" | "if-lost") => {
    refocus.current = focus;
    setDraft(null);
    setErr(null);
  };

  async function save(raw: string, focus: "always" | "if-lost") {
    if (busy.current) return;
    const next = raw.trim();
    if (!next) return setErr("Enter a name.");
    if (next === name) return stop(focus);
    busy.current = true;
    const e = await onSave(next).finally(() => (busy.current = false));
    if (e) setErr(e);
    else stop(focus);
  }

  if (draft === null)
    return (
      <button
        ref={btn}
        className="rn"
        aria-label={`Rename ${kind} ${name}`}
        title="Click to rename"
        onClick={() => setDraft(name)}
      >
        <span className="rn-t">{name}</span>
        <Icon name="edit" className="rn-i" />
      </button>
    );
  return (
    <span className="rn-edit">
      <input
        className="rn-in"
        aria-label={`${kind[0]?.toUpperCase() ?? ""}${kind.slice(1)} name`}
        value={draft}
        // oxlint-disable-next-line jsx-a11y/no-autofocus -- the user just clicked the name to edit it
        autoFocus
        onFocus={(e) => e.currentTarget.select()}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            void save(draft, "always");
          } else if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            stop("always");
          }
        }}
        onBlur={() => (draft.trim() && draft.trim() !== name ? void save(draft, "if-lost") : stop("if-lost"))}
      />
      {err && (
        <span role="alert" className="err rn-err">
          {err}
        </span>
      )}
    </span>
  );
}
