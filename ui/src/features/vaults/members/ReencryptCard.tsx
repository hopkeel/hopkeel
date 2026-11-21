import type { ReencryptEvent } from "../../../bindings";
import { copyText } from "../../../app/clipboard";
import { Icon } from "../../../app/icons";
import { useUi } from "../../../state/ui";
import { openDeepLink } from "../../notify/deepLink";
import { Dot } from "../Dot";
import { runSyncNow } from "../sync";
import { peopleText, secretsText, useReencrypt } from "./reencrypt";

/** How many rotation rows show before "and N more." (M3Reencrypt). */
const SHOWN = 3;
const hhmm = (secs: number) =>
  new Date(secs * 1000).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });

/** The vault's latest re-encryption (M3Reencrypt): progress, done with what to rotate, or not pushed. */
export function ReencryptCard({ vaultId }: Readonly<{ vaultId: string }>) {
  const ev = useReencrypt((s) => s.byVault[vaultId]);
  if (!ev) return null;
  return <ReencryptView ev={ev} />;
}

export function ReencryptView({ ev }: Readonly<{ ev: ReencryptEvent }>) {
  const p = ev.phase;
  const who = ev.people > 0 ? ` for ${peopleText(ev.people)}` : "";
  if (p.phase === "running")
    return (
      <section className="v-card v-re" aria-label="Re-encryption">
        <div className="v-re-h">
          <Dot dot="sync" />
          <b>
            Re-encrypting {secretsText(p.total)}
            {who}…
          </b>
        </div>
        <span className="dim small">
          {ev.subject ? `After revoking ${ev.subject}. ` : ""}Pushes as one signed commit when done; the vault stays
          usable meanwhile.
        </span>
        <div
          className="v-bar"
          role="progressbar"
          aria-valuenow={p.done}
          aria-valuemin={0}
          aria-valuemax={p.total}
          aria-label="Secrets re-encrypted"
        >
          <div style={{ width: `${p.total ? Math.round((p.done / p.total) * 100) : 0}%` }} />
        </div>
        <span className="dim small">
          {p.done} of {p.total}
        </span>
      </section>
    );
  if (p.phase === "done") {
    const list = ev.rotate.map((r) => `${r.label} · ${r.kind}`);
    return (
      <section className="v-card v-re" aria-label="Re-encryption">
        <div className="v-re-h">
          <span className="v-re-ok">
            <Icon name="check" />
          </span>
          <b>
            Re-encrypted {secretsText(ev.secrets)}
            {who} · pushed {hhmm(p.at)}
          </b>
        </div>
        {list.length > 0 && (
          <>
            <div className="v-re-note">
              <span className="v-re-amb">
                <Icon name="alert" />
              </span>
              <span>
                {ev.subject
                  ? `${ev.subject} still has the versions it could read before.`
                  : "Whoever was just removed still has the versions they could read before."}{" "}
                Rotate these {list.length} {list.length === 1 ? "credential" : "credentials"}:
                <ul>
                  {ev.rotate.slice(0, SHOWN).map((r) => (
                    <li key={r.secret} className="mono">
                      {r.label} · {r.kind}
                    </li>
                  ))}
                </ul>
                {list.length > SHOWN && <span className="dim">and {list.length - SHOWN} more.</span>}
              </span>
            </div>
            <div className="v-re-acts">
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void copyText(list.join("\n")).catch(() => {})}
              >
                Copy list
              </button>
              <button type="button" className="btn btn-sm" onClick={() => useUi.getState().openTool("tool:keychain")}>
                Open Keychain
              </button>
            </div>
          </>
        )}
      </section>
    );
  }
  return (
    <section className="v-card v-re" aria-label="Re-encryption">
      <div className="v-re-h">
        <Dot dot="fail" />
        <b>Re-encryption not pushed</b>
      </div>
      <span className="dim small">
        {p.reason}
        {ev.subject ? ` ${ev.subject} stays on the member list until this succeeds.` : ""}
      </span>
      <div className="v-re-acts">
        <button type="button" className="btn btn-sm" onClick={() => void runSyncNow(ev.vault_id)}>
          Retry
        </button>
        <button
          type="button"
          className="btn btn-sm"
          onClick={() => openDeepLink({ vault: { id: ev.vault_id, section: "changes" } })}
        >
          Show log
        </button>
      </div>
    </section>
  );
}
