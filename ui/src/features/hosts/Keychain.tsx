import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { AUTH } from "./common";
import { IdentityEditor } from "./IdentityEditor";
import { KeysPanel } from "./KeysPanel";
import { KnownHostsPanel } from "./KnownHostsPanel";
import "./hosts.css";

const SUBS = ["Identities", "Keys", "Known hosts"] as const;
const slug = (s: string) => s.toLowerCase().replace(/\s+/g, "-");

/** Keychain tool tab: identities, keys and known hosts. */
export function Keychain() {
  const identities = useHosts((s) => s.identities);
  const keys = useHosts((s) => s.keys);
  const refresh = useHosts((s) => s.refresh);
  const [sub, setSub] = useState<(typeof SUBS)[number]>("Identities");
  const [selId, setSelId] = useState<string | null>(null);
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    refresh();
  }, [refresh]);
  // A palette request opens a new identity: switch during render, clear the request after commit.
  const editor = useUi((s) => s.editor);
  const [seenEditor, setSeenEditor] = useState<typeof editor>(null);
  if (editor !== seenEditor) {
    setSeenEditor(editor);
    if (editor?.kind === "identity") {
      setSub("Identities");
      setSelId(null);
    }
  }
  useEffect(() => {
    if (editor?.kind === "identity") useUi.setState({ editor: null });
  }, [editor]);

  function onKey(e: KeyboardEvent) {
    const i = SUBS.indexOf(sub);
    const to = { ArrowRight: i + 1, ArrowLeft: i - 1 }[e.key];
    if (to === undefined) return;
    const next = SUBS[(to + SUBS.length) % SUBS.length];
    if (!next) return;
    setSub(next);
    list.current?.querySelector<HTMLElement>(`[data-sub="${next}"]`)?.focus();
  }
  const count = { Identities: identities.length, Keys: keys.length, "Known hosts": null };

  return (
    <div className="keychain">
      <header className="kc-head">
        <h1>Keychain</h1>
        {/* oxlint-disable-next-line jsx-a11y/interactive-supports-focus -- roving tabindex: each tab is focusable, the tablist itself is not (APG tabs) */}
        <div role="tablist" aria-label="Keychain sections" className="subtabs" ref={list} onKeyDown={onKey}>
          {SUBS.map((s) => (
            <button
              key={s}
              role="tab"
              data-sub={s}
              id={`kc-${slug(s)}`}
              aria-selected={sub === s}
              aria-controls={`kc-panel-${slug(s)}`}
              tabIndex={sub === s ? 0 : -1}
              onClick={() => setSub(s)}
            >
              {s}
              {count[s] !== null && <span className="count">{count[s]}</span>}
            </button>
          ))}
        </div>
      </header>
      <div
        role="tabpanel"
        id="kc-panel-identities"
        aria-labelledby="kc-identities"
        hidden={sub !== "Identities"}
        className="kc-ids"
      >
        <div className="kc-list">
          <button className="btn btn-sm btn-primary" onClick={() => setSelId(null)}>
            New identity
          </button>
          <ul aria-label="Identities">
            {identities.map((i) => (
              <li key={i.id}>
                <button className="kc-item" aria-current={selId === i.id || undefined} onClick={() => setSelId(i.id)}>
                  <span className="avatar" aria-hidden="true">
                    {i.label.slice(0, 1).toUpperCase()}
                  </span>
                  <span>
                    <b>{i.label}</b>
                    <br />
                    <span className="dim">
                      {i.username} · {AUTH[i.auth_type]}
                    </span>
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </div>
        <IdentityEditor identityId={selId} onDone={setSelId} />
      </div>
      <div role="tabpanel" id="kc-panel-keys" aria-labelledby="kc-keys" hidden={sub !== "Keys"}>
        <KeysPanel />
      </div>
      <div role="tabpanel" id="kc-panel-known-hosts" aria-labelledby="kc-known-hosts" hidden={sub !== "Known hosts"}>
        {sub === "Known hosts" && <KnownHostsPanel />}
      </div>
    </div>
  );
}
