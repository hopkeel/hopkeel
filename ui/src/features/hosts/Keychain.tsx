import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useHosts } from "../../state/hosts";
import { onOpenEditor, requestEditor, useUi } from "../../state/ui";
import { AUTH } from "./common";
import { KeysPanel } from "./KeysPanel";
import { KnownHostsPanel } from "./KnownHostsPanel";
import "./hosts.css";
import { Icon } from "../../app/icons";

const SUBS = ["Identities", "Keys", "Known hosts"] as const;
const slug = (s: string) => s.toLowerCase().replace(/\s+/g, "-");

/** Keychain tool tab: identities, keys and known hosts. */
export function Keychain() {
  const identities = useHosts((s) => s.identities);
  const keys = useHosts((s) => s.keys);
  const refresh = useHosts((s) => s.refresh);
  const [sub, setSub] = useState<(typeof SUBS)[number]>("Identities");
  // The identity open in the flyover, if any, is the current one in the list.
  const selId = useUi((s) => (s.editor?.kind === "identity" ? s.editor.id : undefined));
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    refresh();
  }, [refresh]);
  // The palette's New identity. When the Keychain is not open yet it mounts on exactly this state.
  useEffect(
    () =>
      onOpenEditor((kind) => {
        if (kind !== "identity") return;
        setSub("Identities");
      }),
    [],
  );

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
          <button className="btn btn-sm btn-primary" onClick={() => requestEditor({ kind: "identity", id: null })}>
            <Icon name="add" />
            New identity
          </button>
          <ul aria-label="Identities">
            {identities.map((i) => (
              <li key={i.id}>
                <button
                  className="kc-item"
                  aria-current={selId === i.id || undefined}
                  onClick={() => requestEditor({ kind: "identity", id: i.id })}
                >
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
