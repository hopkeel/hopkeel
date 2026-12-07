import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useHosts, useInView } from "../../state/hosts";
import { useVaultLook, vaultInk } from "../vaults/colours";
import { onOpenEditor, requestEditor, useUi } from "../../state/ui";
import { AUTH } from "./common";
import { KeysPanel } from "./KeysPanel";
import { KnownHostsPanel } from "./KnownHostsPanel";
import "./hosts.css";
import { Icon } from "../../app/icons";
import { ItemMenu, useItemMenu } from "../../app/ItemMenu";
import { MENU_ICON } from "../../app/menuIcons";
import { rovingTo } from "../../app/Segmented";

const SUBS = ["Identities", "Keys", "Known hosts"] as const;
const slug = (s: string) => s.toLowerCase().replace(/\s+/g, "-");

/** Keychain tool tab: identities, keys and known hosts. */
export function Keychain() {
  const inView = useInView();
  const identities = useHosts((s) => s.identities).filter(inView);
  const look = useVaultLook(useHosts((s) => s.navVault ?? s.vault?.id ?? null));
  const refresh = useHosts((s) => s.refresh);
  const [sub, setSub] = useState<(typeof SUBS)[number]>("Identities");
  // An identity's context menu: its click, as a menu (A-09).
  const menu = useItemMenu();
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

  // "Edit key…" from elsewhere: the Keys section (Keys selects the key and clears the request).
  const keyAsked = useUi((s) => (s.itemFocus?.kind === "key" ? s.itemFocus : null));
  const [tookKey, setTookKey] = useState<typeof keyAsked>(null);
  if (keyAsked && keyAsked !== tookKey) {
    setTookKey(keyAsked);
    setSub("Keys");
  }

  function onKey(e: KeyboardEvent) {
    const to = rovingTo(e.key, SUBS.indexOf(sub), SUBS.length);
    const next = to === null ? undefined : SUBS[to];
    if (!next) return;
    e.preventDefault();
    setSub(next);
    list.current?.querySelector<HTMLElement>(`[data-sub="${next}"]`)?.focus();
  }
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
            </button>
          ))}
        </div>
        {/* One vault in view: which one, said once and quietly. Known hosts belong to this device, not a vault, so
            their list says none (owner R1 review F9). */}
        {sub !== "Known hosts" && (
          <p className="kc-in dim small">
            <span className="vdot" style={vaultInk(look.colour)} aria-hidden="true" />
            In {look.name}
          </p>
        )}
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
                  onContextMenu={menu.onContextMenu(i.id)}
                  onKeyDown={(e) => void menu.onKey(i.id, e)}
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
                <ItemMenu
                  m={menu}
                  id={i.id}
                  items={[
                    {
                      id: "edit",
                      label: "Edit…",
                      icon: MENU_ICON.edit,
                      onClick: () => requestEditor({ kind: "identity", id: i.id }),
                    },
                  ]}
                  menuLabel={`Actions for identity ${i.label}`}
                />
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
