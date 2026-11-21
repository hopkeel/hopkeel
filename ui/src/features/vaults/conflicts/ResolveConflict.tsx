import { useEffect, useState } from "react";
import { commands, type ConflictDto, type ResolveChoiceDto } from "../../../bindings";
import { isAppError } from "../../../app/guards";
import { errText, useHosts } from "../../../state/hosts";
import { showEditor } from "../../../state/ui";
import { BlockedHint, Flyover } from "../../hosts/common";
import { AutoRow, EarlierMine, FieldRow, sideHeads, type Pick } from "./ConflictRows";
import { loadConflicts, useConflicts } from "./store";
import "./conflicts.css";

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** The lead line (M3Conflicts): who changed the host, how much merged on its own, what is left. */
function lead(d: ConflictDto): string {
  const who = d.theirs_by ? `You and ${d.theirs_by}` : "You and someone else";
  const tail = `Nothing syncs for ${d.host_label} until you resolve it.`;
  if (d.whole_file) return `${who} both changed ${d.host_label} since the last sync: keep yours or theirs. ${tail}`;
  const merged = d.auto.filter((a) => a.from !== "same").length;
  return `${who} both changed ${d.host_label} since the last sync. ${plural(merged, "field merged on its own", "fields merged on their own")}; ${plural(d.fields.length, "needs you", "need you")}. ${tail}`;
}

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

  const missing = d?.fields.filter((f) => !picks[f.key]).length ?? 1;
  const block = !d ? "Loading…" : missing > 0 ? "Choose mine, theirs or an edit for every field" : null;

  async function resolve() {
    if (!d || block || busy) return;
    setBusy(true);
    setErr(null);
    const choices: ResolveChoiceDto[] = d.fields.map((f) => {
      const p = picks[f.key];
      return {
        key: f.key,
        choice: p === "edit" ? { edit: edits[f.key] ?? f.theirs } : p === "mine" ? "mine" : "theirs",
      };
    });
    const host = useConflicts.getState().byVault[vaultId]?.find((c) => c.path === path)?.host_id ?? null;
    try {
      const r = await commands.resolveConflict(vaultId, path, choices, d.seen);
      if (r.field_errors.length > 0) {
        setErrors(Object.fromEntries(r.field_errors.filter((e) => e.key).map((e) => [e.key, e.message])));
        setErr(r.field_errors.find((e) => !e.key)?.message ?? null);
        return;
      }
      // "Pushed" only when the round after says so; anything else (offline, a failed round) waits for a later sync.
      const queued = r.state?.type !== "UpToDate" && r.state?.type !== "Conflicts";
      useConflicts.setState({
        status: queued
          ? `${d.host_label} is resolved. It reaches the team at the next sync.`
          : `${d.host_label} is resolved and pushed.`,
      });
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
      if (isAppError(e) && e.kind === "Conflict") {
        setErr("This conflict changed since it was shown. Check it again.");
        void commands.conflictDetail(vaultId, path).then(setD, (x: unknown) => setErr(errText(x)));
      } else setErr(errText(e));
    } finally {
      setBusy(false);
    }
  }

  const heads = d ? sideHeads(d) : (["Mine", "Theirs"] as const);
  const who = d?.theirs_by ?? "the server";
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
            {busy ? "Resolving…" : "Resolve and push"}
          </button>
        </>
      }
    >
      {err && (
        <p role="alert" className="banner">
          {err}
        </p>
      )}
      {d && (
        <>
          <p className="cf-lead">{lead(d)}</p>
          {!d.whole_file && (
            <div className="seg cf-show" role="group" aria-label="Show">
              <button type="button" aria-pressed={!whole} onClick={() => setWhole(false)}>
                Conflicts only
              </button>
              <button type="button" aria-pressed={whole} onClick={() => setWhole(true)}>
                Whole host
              </button>
            </div>
          )}
          <section className="cf-sec" aria-label={`${d.host_label} fields`}>
            {rows.map(({ el }) =>
              "f" in el ? (
                <FieldRow
                  key={el.f.key}
                  f={el.f}
                  heads={heads}
                  pick={picks[el.f.key]}
                  edit={edits[el.f.key] ?? el.f.theirs}
                  error={errors[el.f.key]}
                  onPick={(p) => setPicks((x) => ({ ...x, [el.f.key]: p }))}
                  onEdit={(v) => setEdits((x) => ({ ...x, [el.f.key]: v }))}
                />
              ) : (
                <AutoRow key={el.a.key} a={el.a} who={who} />
              ),
            )}
          </section>
          <EarlierMine d={d} />
        </>
      )}
    </Flyover>
  );
}
