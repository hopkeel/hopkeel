import { useState, type ReactNode } from "react";
import { forgetAnswers, setWhere } from "../../extensions/prefs";
import type { Where } from "../../extensions/types";

const words = (s: string) =>
  s
    .split(",")
    .map((w) => w.trim())
    .filter(Boolean);

/** Comma-separated tags or folders; the draft is kept as typed, the parsed list is saved. */
function ListInput({ label, value, onChange }: { label: string; value: string[]; onChange: (v: string[]) => void }) {
  const [draft, setDraft] = useState(value.join(", "));
  // Changed from outside (another window of this page, a reset): show the new list unless the draft already says it.
  const key = value.join("\n");
  const [seen, setSeen] = useState(key);
  if (key !== seen) {
    setSeen(key);
    if (words(draft).join("\n") !== key) setDraft(value.join(", "));
  }
  return (
    <input
      className="ext-inp ext-list-inp"
      aria-label={label}
      placeholder={label === "Tags" ? "docker, web" : "prod/"}
      value={draft}
      onChange={(e) => {
        setDraft(e.target.value);
        onChange(words(e.target.value));
      }}
    />
  );
}

/** All hosts, hosts matching tags or folders, or ask once per host (answers kept until forgotten). `answers` counts
 * hosts that still exist; Forget shows only in Ask mode (ui-b M7). */
export function WhereItRuns({ id, where, answers }: { id: string; where: Where; answers: number }) {
  const match = where.mode === "match" ? where : { mode: "match" as const, tags: [], folders: [] };
  const chip = (xs: string[]) => <span className="ext-chip">{xs.length ? xs.join(", ") : "…"}</span>;
  const radio = (w: Where, label: ReactNode) => (
    <label className="ext-radio">
      <input type="radio" name={`where-${id}`} checked={where.mode === w.mode} onChange={() => setWhere(id, w)} />
      {label}
    </label>
  );
  return (
    <fieldset className="ext-set">
      <legend>Where it runs</legend>
      <div className="ext-radios">
        {radio({ mode: "all" }, "All hosts")}
        {radio(
          match,
          <>
            Only hosts tagged {chip(match.tags)} or in folder {chip(match.folders)}
          </>,
        )}
        {where.mode === "match" && (
          <div className="ext-match">
            <ListInput label="Tags" value={where.tags} onChange={(tags) => setWhere(id, { ...where, tags })} />
            <ListInput
              label="Folders"
              value={where.folders}
              onChange={(folders) => setWhere(id, { ...where, folders })}
            />
          </div>
        )}
        {radio({ mode: "ask" }, "Ask the first time on each host")}
        {where.mode === "ask" && answers > 0 && (
          <button className="ext-link ext-forget" onClick={() => forgetAnswers(id)}>
            Forget {answers} host {answers === 1 ? "answer" : "answers"}
          </button>
        )}
      </div>
    </fieldset>
  );
}
