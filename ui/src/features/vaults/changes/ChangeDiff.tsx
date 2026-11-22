import { useEffect, useRef, useState } from "react";
import { commands, type ChangeDiffDto, type FieldDiffDto } from "../../../bindings";
import { Icon } from "../../../app/icons";
import { errText } from "../../../state/hosts";
import { ChangeActions, KindTag, titleOf } from "./ChangeCard";
import { useChangesRev, useOutcome, when } from "./actions";

/** Field names as the host editor shows them; anything else as its key path. */
const FIELD: Record<string, string> = {
  hostname: "Address",
  port: "Port",
  username: "User",
  jump: "Jump through",
  identity: "Identity",
  tags: "Tags",
  label: "Name",
  "proxy.password": "Proxy password",
  "auth.secret": "Password",
  "auth.key": "Key",
  "totp.secret": "One-time code secret",
};
const fieldName = (f: string) => FIELD[f] ?? f;

/** "No member signature · parents e03aa91 (trusted) and 7b2f1c0 · 1 host changed · 18:02" */
function meta(d: ChangeDiffDto): string {
  const p = d.parents.map((x) => `${x.short}${x.trusted ? " (trusted)" : ""}`);
  const n = d.files.length;
  const hosts = n > 0 && d.files.every((f) => f.path.startsWith("hosts/") && !f.path.endsWith("/_folder.toml"));
  const what = hosts ? (n === 1 ? "host" : "hosts") : n === 1 ? "file" : "files";
  const files = `${n} ${what} changed`;
  return [
    d.change.who ?? "No member signature",
    p.length > 1 ? `parents ${p.join(" and ")}` : `parent ${p[0] ?? "none"}`,
    files,
    when(d.change.time),
  ].join(" · ");
}

/** One file of a change: its fields (changed first), then the file diff. `labels`: the two sides' names. */
export function FileCard({
  f,
  base,
  incoming,
  labels = ["Trusted", "Incoming"],
}: Readonly<{ f: FieldDiffDto; base: string; incoming: string; labels?: readonly [string, string] }>) {
  const [all, setAll] = useState(false);
  const rows = all ? f.rows : f.rows.filter((r) => r.changed);
  return (
    <>
      <section className="ch-card" aria-label={f.host}>
        <div className="ch-h">
          <h3>{f.host}</h3>
          {f.security && (
            <span className="ch-flag">
              <Icon name="warn" />
              Security-relevant
            </span>
          )}
          <span className="ch-sp" />
          {f.rows.some((r) => !r.changed) && (
            <button type="button" className="btn btn-sm" aria-pressed={all} onClick={() => setAll(!all)}>
              Show unchanged fields
            </button>
          )}
        </div>
        {rows.length > 0 && (
          <div className="ch-kv" role="table" aria-label={`${f.host} fields`}>
            <div role="row" className="ch-kr">
              <span role="columnheader">Field</span>
              <span role="columnheader">
                {labels[0]} · {base}
              </span>
              <span role="columnheader">
                {labels[1]} · {incoming}
              </span>
            </div>
            {rows.map((r) => (
              <div role="row" className="ch-kr" key={r.field}>
                <span role="cell" className="dim">
                  {fieldName(r.field)}
                </span>
                <span role="cell" className={r.sealed ? "ch-sec" : "mono"}>
                  {r.trusted}
                </span>
                <span role="cell" className={r.sealed ? "ch-sec" : r.security ? "mono ch-amb" : "mono"}>
                  {r.incoming}
                </span>
              </div>
            ))}
          </div>
        )}
      </section>
      <section className="ch-card" aria-label={`File diff ${f.path}`}>
        <div className="ch-h">
          <h3>File diff</h3>
          <span className="dim mono small">{f.path}</span>
        </div>
        <pre className="ch-diff">
          {f.file_diff.split("\n").map((l, i) => (
            <span key={i} className={l.startsWith("-") ? "ch-del" : l.startsWith("+") ? "ch-add" : undefined}>
              {l}
              {"\n"}
            </span>
          ))}
        </pre>
      </section>
    </>
  );
}

/** M3Review B: one change, field view first, then the file diff. Secrets read only "sealed" / "changed". `crumb` names
 * the page it was opened from (Changes, Activity); `short` is the engine's short id the opening card showed. */
export function ChangeDiff({
  vaultId,
  id,
  short,
  onBack,
  crumb = "Changes",
}: Readonly<{ vaultId: string; id: string; short?: string; onBack: (ignored: boolean) => void; crumb?: string }>) {
  const rev = useChangesRev((s) => s.rev);
  const { err: actErr, status } = useOutcome(vaultId);
  const heading = useRef<HTMLHeadingElement>(null);
  // Accept and Endorse take their own button away: focus goes back to the heading once the diff has reloaded.
  const refocus = useRef<number | null>(null);
  const [d, setD] = useState<ChangeDiffDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    commands.changeDiff(vaultId, id).then(
      (x) => live && (setD(x), setErr(null)),
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- rev is the trigger: reload after an action here
  }, [vaultId, id, rev]);
  // Opening the diff moves focus to its heading, once (A-05).
  const loaded = d !== null;
  useEffect(() => {
    if (loaded) heading.current?.focus();
  }, [loaded]);
  useEffect(() => {
    if (refocus.current !== null && rev >= refocus.current && d) {
      refocus.current = null;
      heading.current?.focus();
    }
  }, [d, rev]);
  const base = d?.parents[0]?.short ?? "—";
  return (
    <div className="ch-page">
      <div className="ch-crumb small">
        <button type="button" className="link-btn" onClick={() => onBack(false)}>
          {crumb}
        </button>{" "}
        › {d?.change.short ?? short ?? (err ? "Change" : "…")}
      </div>
      {(actErr ?? err) && (
        <p role="alert" className="err">
          {actErr ?? err}
        </p>
      )}
      <p role="status" className="v-sronly">
        {status}
      </p>
      {d && (
        <>
          <div className="ch-ph">
            <h2 ref={heading} tabIndex={-1}>
              <KindTag kind={d.change.kind} />
              {titleOf(d.change)}
            </h2>
            <span className="ch-sp" />
            <ChangeActions
              vaultId={vaultId}
              c={d.change}
              onActed={(a) => {
                if (a === "ignore") onBack(true);
                else refocus.current = useChangesRev.getState().rev;
              }}
            />
          </div>
          <span className="ch-meta">{meta(d)}</span>
          {d.files.map((f) => (
            <FileCard key={f.path} f={f} base={base} incoming={d.change.short} />
          ))}
        </>
      )}
      {!d && !err && <p className="dim">Loading…</p>}
    </div>
  );
}
