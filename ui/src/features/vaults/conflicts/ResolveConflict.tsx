import { useEffect, useState } from "react";
import { commands, type ConflictDto, type ResolveChoiceDto } from "../../../bindings";
import { isAppError } from "../../../app/guards";
import { errText, useHosts } from "../../../state/hosts";
import { showEditor } from "../../../state/ui";
import { BlockedHint, Flyover } from "../../hosts/common";
import { AutoRow, EarlierMine, FieldRow, fromOther, sideHeads, type Pick } from "./ConflictRows";
import { keepUnchanged, keyOf, lead, outcome } from "./copy";
import { announceResolved, loadConflicts, useConflicts } from "./store";
import "./conflicts.css";
import { Segmented } from "../../../app/Segmented";
import { Callout } from "../../../app/Callout";

/** Resolve conflict (M3Conflicts): one conflicted file's fields beside both sides; Mine, Theirs or Edit per field, then
 * one signed change and a sync. Cancel and Escape change nothing; Tab stays inside while it is open. */
export function ResolveConflict({
  vaultId,
  path,
  onClose,
}: Readonly<{ vaultId: string; path: string; onClose: () => void }>) {
  const [d, setD] = useState<ConflictDto | null>(null);
  const [whole, setWhole] = useState(true);
  const [picks, setPicks] = useState<Readonly<Record<string, Pick>>>({});
  const [edits, setEdits] = useState<Readonly<Record<string, string>>>({});
  const [errors, setErrors] = useState<Readonly<Record<string, string>>>({});
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    commands.conflictDetail(vaultId, path).then(
      (x) => live && (setD(x), setErr(null)),
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
  }, [vaultId, path]);

  const missing = d?.fields.filter((f) => !picks[keyOf(f)]).length ?? 1;
  const block = !d ? "Loading…" : missing > 0 ? "Choose mine, theirs or an edit for every field" : null;

  /** The view changed under the flyover: show it again; picks stay only on fields whose sides are as they were. */
  function reloaded(now: ConflictDto) {
    const was = d?.fields ?? [];
    setPicks((x) => keepUnchanged(was, now.fields, x));
    setEdits((x) => keepUnchanged(was, now.fields, x));
    setErrors((x) => keepUnchanged(was, now.fields, x));
    setD(now);
  }

  async function resolve() {
    if (!d || block || busy) return;
    setBusy(true);
    setErr(null);
    const choices: ResolveChoiceDto[] = d.fields.map((f) => {
      const k = keyOf(f);
      const p = picks[k];
      return {
        key: f.key,
        choice: p === "edit" ? { edit: edits[k] ?? f.theirs_raw ?? "" } : p === "mine" ? "mine" : "theirs",
      };
    });
    const host = useConflicts.getState().byVault[vaultId]?.find((c) => c.path === path)?.host_id ?? null;
    try {
      const r = await commands.resolveConflict(vaultId, path, choices, d.seen);
      if (r.field_errors.length > 0) {
        const shown = new Set(d.fields.map(keyOf));
        setErrors(Object.fromEntries(r.field_errors.map((e) => [e.key.join("."), e.message])));
        // An error for the file, or for a field not on show (a sealed value that merged on its own), goes on top.
        setErr(r.field_errors.find((e) => !shown.has(e.key.join(".")) || e.key.length === 0)?.message ?? null);
        return;
      }
      announceResolved(outcome(d.host_label, r.state));
      void useHosts.getState().refresh();
      void loadConflicts(vaultId);
      if (r.next) return showEditor({ kind: "conflict", vaultId, path: r.next });
      showEditor(null);
      // Focus goes to the host row once the flyover has gone (it would return to an invoker that may be gone).
      requestAnimationFrame(() => {
        if (host) document.querySelector<HTMLElement>(`[data-host="${CSS.escape(host)}"]`)?.focus();
      });
    } catch (e) {
      // Changed since it was shown (a sync moved it): show it again to choose against what is there now.
      // Resolved elsewhere meanwhile: say so, and go on to the next one waiting (or close).
      if (isAppError(e) && e.kind === "NotFound") {
        announceResolved(`${d.host_label} was already resolved.`);
        void useHosts.getState().refresh();
        const next = (await loadConflicts(vaultId)).find((c) => c.path !== path)?.path;
        showEditor(next ? { kind: "conflict", vaultId, path: next } : null);
      } else if (isAppError(e) && e.kind === "Stale") {
        setErr("This conflict changed since it was shown. Check it again.");
        void commands.conflictDetail(vaultId, path).then(reloaded, (x: unknown) => setErr(errText(x)));
      } else setErr(errText(e));
    } finally {
      setBusy(false);
    }
  }

  const heads = d ? sideHeads(d) : (["Mine", "Theirs"] as const);
  const from = d ? fromOther(d) : "";
  const rows = d
    ? [
        ...d.fields.map((f) => ({ pos: f.pos, el: { f } as const })),
        ...(whole ? d.auto.map((a) => ({ pos: a.pos, el: { a } as const })) : []),
      ].sort((x, y) => x.pos - y.pos)
    : [];
  return (
    <Flyover
      title="Resolve conflict"
      subtitle={d?.place}
      onClose={onClose}
      trap
      footer={
        <>
          <BlockedHint reason={busy ? null : block} />
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn btn-p" aria-disabled={!!block || busy} onClick={() => void resolve()}>
            {busy ? "Resolving…" : "Resolve and send"}
          </button>
        </>
      }
    >
      {err && (
        <Callout tone="warn" role="alert">
          {err}
        </Callout>
      )}
      {d && (
        <>
          <p className="cf-lead">{lead(d)}</p>
          {!d.whole_file && (
            <Segmented
              mode="pressed"
              className="cf-show"
              aria-label="Show"
              options={[
                { value: "conflicts", label: "Conflicts only" },
                { value: "whole", label: "Whole host" },
              ]}
              value={whole ? "whole" : "conflicts"}
              onChange={(v) => setWhole(v === "whole")}
            />
          )}
          <section className="cf-sec" aria-label={`${d.host_label} fields`}>
            {rows.map(({ el }) =>
              "f" in el ? (
                <FieldRow
                  key={keyOf(el.f)}
                  f={el.f}
                  heads={heads}
                  pick={picks[keyOf(el.f)]}
                  edit={edits[keyOf(el.f)] ?? el.f.theirs_raw ?? ""}
                  error={errors[keyOf(el.f)]}
                  onPick={(p) => {
                    const k = keyOf(el.f);
                    setPicks((x) => ({ ...x, [k]: p }));
                    // A field's error is about the choice it was made for.
                    setErrors(({ [k]: _gone, ...rest }) => rest);
                  }}
                  onEdit={(v) => setEdits((x) => ({ ...x, [keyOf(el.f)]: v }))}
                />
              ) : (
                <AutoRow key={keyOf(el.a)} a={el.a} from={from} />
              ),
            )}
          </section>
          <EarlierMine d={d} />
        </>
      )}
    </Flyover>
  );
}
