import { useEffect, useState } from "react";
import { useSnippets } from "../../state/snippets";
import { useUi } from "../../state/ui";
import "../hosts/hosts.css";
import { SnippetEditor } from "./SnippetEditor";
import { Icon } from "../../app/icons";
import { ItemMenu, useItemMenu, type MenuItem } from "../../app/ItemMenu";
import { Confirm } from "../hosts/common";
import { MENU_ICON } from "../../app/menuIcons";

const setDirty = (name: string | null) => useUi.setState({ snippetDirty: name });

/** Snippets tool tab: list on the left, editor on the right (same layout as the Keychain). */
export function SnippetsTab() {
  const snippets = useSnippets((s) => s.snippets);
  const refresh = useSnippets((s) => s.refresh);
  const [selId, setSelId] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  useEffect(() => void refresh(), [refresh]);
  const sel = snippets.find((s) => s.id === selId) ?? null;
  // The open editor's unsaved name ("uptime", "the new snippet"), or null while it has no changes. In the ui store so
  // Install and restart can wait for it too.
  const dirty = useUi((s) => s.snippetDirty);
  // Every switch away from the open snippet (a row, New snippet, a row's Edit… or Delete…, "Edit snippet…" from
  // elsewhere) goes through `go`: unsaved changes ask first, with the host editor's own words (review I1). `pending`
  // is the switch waiting on that answer: which snippet (null: a new one), and whether to ask to delete it.
  type Switch = { id: string | null; del: boolean };
  const [pending, setPending] = useState<Switch | null>(null);
  const apply = (to: Switch) => {
    setSelId(to.id);
    setAsking(to.del);
  };
  const go = (to: Switch) => (dirty !== null && to.id !== selId ? setPending(to) : apply(to));
  // "Edit snippet…" from elsewhere (a change in the Sync center, Activity): handled as the request arrives (each
  // request is a new object), then the request is done.
  const asked = useUi((s) => (s.itemFocus?.kind === "snippet" ? s.itemFocus : null));
  const [took, setTook] = useState<typeof asked>(null);
  if (asked && asked !== took) {
    setTook(asked);
    go({ id: asked.id, del: false });
  }
  useEffect(() => {
    if (asked) useUi.setState({ itemFocus: null });
  }, [asked]);
  const pick = (id: string | null) => go({ id, del: false });
  // A snippet row's context menu: what its click and its editor offer (A-09).
  const menu = useItemMenu();
  const items = (id: string): MenuItem[] => [
    { id: "edit", label: "Edit…", icon: MENU_ICON.edit, onClick: () => pick(id) },
    {
      id: "delete",
      label: "Delete…",
      icon: MENU_ICON.delete,
      danger: true,
      sep: true,
      onClick: () => go({ id, del: true }),
    },
  ];
  return (
    <div className="keychain">
      <header className="kc-head">
        <h1>Snippets</h1>
      </header>
      <div className="kc-ids">
        <div className="kc-list">
          <button className="btn btn-sm btn-primary" onClick={() => pick(null)}>
            <Icon name="add" />
            New snippet
          </button>
          {snippets.length === 0 && (
            <p className="dim">Save a command once, then run it in any terminal from the command palette.</p>
          )}
          <ul aria-label="Snippets">
            {snippets.map((s) => (
              <li key={s.id}>
                <button
                  className="kc-item"
                  aria-current={selId === s.id || undefined}
                  onClick={() => pick(s.id)}
                  onContextMenu={menu.onContextMenu(s.id)}
                  onKeyDown={(e) => void menu.onKey(s.id, e)}
                >
                  <b>{s.label}</b>
                </button>
                <ItemMenu m={menu} id={s.id} items={items(s.id)} menuLabel={`Actions for snippet ${s.label}`} />
              </li>
            ))}
          </ul>
        </div>
        <SnippetEditor
          key={sel?.id ?? "new"}
          snippet={sel}
          // After a save or delete there is nothing left unsaved: no ask.
          onDone={(id) => apply({ id, del: false })}
          asking={asking}
          setAsking={setAsking}
          onDirty={setDirty}
        />
      </div>
      {pending !== null && (
        <Confirm
          title={`Discard your changes to ${dirty ?? "this snippet"}?`}
          body="They haven't been saved."
          action="Discard"
          cancel="Keep editing"
          onConfirm={async () => {
            setDirty(null);
            apply(pending);
            setPending(null);
            return null;
          }}
          onClose={() => setPending(null)}
          // Back into the editor either way (what opened the confirm may be a closed menu or another tab).
          finalFocus={() => document.querySelector<HTMLElement>(".keychain form.editor input") ?? true}
        />
      )}
    </div>
  );
}
