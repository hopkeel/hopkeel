import { useRef, useState } from "react";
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
  const stop = () => {
    setDraft(null);
    setErr(null);
  };

  async function save(next: string) {
    if (busy.current) return;
    if (!next.trim()) return setErr("Enter a name.");
    if (next === name) return stop();
    busy.current = true;
    const e = await onSave(next).finally(() => (busy.current = false));
    if (e) setErr(e);
    else stop();
  }

  if (draft === null)
    return (
      <button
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
            void save(draft);
          } else if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            stop();
          }
        }}
        onBlur={() => (draft.trim() && draft !== name ? void save(draft) : stop())}
      />
      {err && (
        <span role="alert" className="err rn-err">
          {err}
        </span>
      )}
    </span>
  );
}
