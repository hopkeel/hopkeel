import type { ConflictAutoDto, ConflictDto, ConflictFieldDto } from "../../../bindings";
import { when } from "../changes/actions";
import { keyOf, otherSide } from "./copy";

export type Pick = "mine" | "theirs" | "edit";

const FROM: Record<ConflictAutoDto["from"], (other: string) => string> = {
  same: () => "same",
  you: () => "from you",
  theirs: (other) => other,
  both: () => "both kept",
};

/** "Mine · 17:40" and "Theirs · Priya 18:02"; the other side unnamed unless the team's verifier names it. */
export function sideHeads(d: ConflictDto): readonly [string, string] {
  const mine = d.mine_at === null ? "Mine" : `Mine · ${when(d.mine_at)}`;
  const who = d.theirs_by ?? "from the server";
  return [mine, `Theirs · ${who}${d.theirs_at === null ? "" : ` ${when(d.theirs_at)}`}`];
}

const STEP: Partial<Record<string, number>> = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 };
const PICK_LABEL: Record<Pick, string> = { mine: "Mine", theirs: "Theirs", edit: "Edit" };

/** "from Priya", "from laptop-2" or "from the server". */
export const fromOther = (d: ConflictDto) => `from ${otherSide(d)}`;

/** A field that merged on its own: its value and where it came from. */
export function AutoRow({ a, from }: Readonly<{ a: ConflictAutoDto; from: string }>) {
  return (
    <div className="cf-auto" data-testid="cf-row" data-key={keyOf(a)}>
      <span className="cf-k">{a.label}</span>
      <span className={a.secret ? "cf-v cf-sealed" : "cf-v mono"}>{a.value ?? "removed"}</span>
      <span className="cf-from dim small">{FROM[a.from](from)}</span>
    </div>
  );
}

/** A field to choose: both sides, then Mine / Theirs (and Edit, never for a secret), with its edit and error. */
export function FieldRow({
  f,
  heads,
  pick,
  edit,
  error,
  onPick,
  onEdit,
}: Readonly<{
  f: ConflictFieldDto;
  heads: readonly [string, string];
  pick: Pick | undefined;
  edit: string;
  error: string | undefined;
  onPick: (p: Pick) => void;
  onEdit: (v: string) => void;
}>) {
  const picks: readonly Pick[] = f.editable ? ["mine", "theirs", "edit"] : ["mine", "theirs"];
  const errId = `cf-err-${keyOf(f) || "file"}`;
  const val = (v: string) => <div className={f.secret ? "cf-v cf-sealed" : "cf-v mono"}>{v}</div>;
  return (
    <div className="cf-conf" data-testid="cf-row" data-key={keyOf(f)}>
      <div className="cf-sides">
        <span className="cf-k">{f.label}</span>
        <div>
          <div className="cf-k">{heads[0]}</div>
          {val(f.mine)}
        </div>
        <div>
          <div className="cf-k">{heads[1]}</div>
          {val(f.theirs)}
        </div>
      </div>
      <div className="cf-picks">
        <div className="seg" role="radiogroup" aria-label={`Keep for ${f.label}`}>
          {picks.map((p) => (
            <button
              key={p}
              type="button"
              role="radio"
              aria-checked={pick === p}
              // One Tab stop (A-03): the chosen one, else the first.
              tabIndex={(pick ?? picks[0]) === p ? 0 : -1}
              data-pick={p}
              onClick={() => onPick(p)}
              onKeyDown={(e) => {
                const step = STEP[e.key];
                if (!step) return;
                e.preventDefault();
                const next = picks[(picks.indexOf(p) + step + picks.length) % picks.length] ?? p;
                onPick(next);
                e.currentTarget.parentElement?.querySelector<HTMLElement>(`[data-pick="${next}"]`)?.focus();
              }}
            >
              {PICK_LABEL[p]}
            </button>
          ))}
        </div>
      </div>
      {pick === "edit" && (
        <input
          className="cf-edit mono"
          value={edit}
          aria-label={`${f.label}, your edit`}
          aria-invalid={error ? true : undefined}
          aria-describedby={error ? errId : undefined}
          onChange={(e) => onEdit(e.target.value)}
        />
      )}
      {error && (
        <p id={errId} role="alert" className="err small">
          {error}
        </p>
      )}
    </div>
  );
}

/** "Earlier versions of mine (N)": local versions a repeat conflict kept, to recover a lost edit by hand. */
export function EarlierMine({ d }: Readonly<{ d: ConflictDto }>) {
  if (d.earlier_mine.length === 0) return null;
  return (
    <details className="cf-earlier">
      <summary className="dim small">Earlier versions of mine ({d.earlier_mine.length})</summary>
      <ul>
        {d.earlier_mine.map((e, i) => (
          // The list is one response's, newest first, never reordered (R-08).
          // oxlint-disable-next-line react/no-array-index-key -- static list from one response
          <li key={i} className="small">
            <span className="dim">{e.at === null ? "Earlier" : when(e.at)}</span>
            {e.deleted
              ? " · deleted the file"
              : e.fields.map((x) => (
                  <span key={x.label}>
                    {" · "}
                    {x.label} <span className="mono">{x.value}</span>
                  </span>
                ))}
          </li>
        ))}
      </ul>
      {d.earlier_dropped > 0 && (
        <p className="dim small">
          {d.earlier_dropped} older {d.earlier_dropped === 1 ? "version wasn't" : "versions weren't"} kept.
        </p>
      )}
    </details>
  );
}
