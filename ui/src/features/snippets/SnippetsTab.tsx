import { useEffect, useState } from "react";
import { useSnippets } from "../../state/snippets";
import { useUi } from "../../state/ui";
import "../hosts/hosts.css";
import { SnippetEditor } from "./SnippetEditor";
import { Icon } from "../../app/icons";
import { ItemMenu, useItemMenu, type MenuItem } from "../../app/ItemMenu";
import { Confirm } from "../hosts/common";

/** Snippets tool tab: list on the left, editor on the right (same layout as the Keychain). */
export function SnippetsTab() {
  const snippets = useSnippets((s) => s.snippets);
  const refresh = useSnippets((s) => s.refresh);
  const [selId, setSelId] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  useEffect(() => void refresh(), [refresh]);
  const sel = snippets.find((s) => s.id === selId) ?? null;
  // The open editor's unsaved name ("uptime", "the new snippet"), or null while it has no changes.
  const [dirty, setDirty] = useState<string | null>(null);
  // "Edit snippet…" from elsewhere (a change in the Sync center, Activity): select it as the request arrives (each
  // request is a new object), then the request is done. Unsaved changes to another snippet ask first, with the host
  // editor's own words (review I1); `pending` is the snippet waiting on that answer.
  const asked = useUi((s) => (s.itemFocus?.kind === "snippet" ? s.itemFocus : null));
  const [took, setTook] = useState<typeof asked>(null);
  const [pending, setPending] = useState<string | null>(null);
  if (asked && asked !== took) {
    setTook(asked);
    if (dirty !== null && asked.id !== selId) setPending(asked.id);
    else {
      setSelId(asked.id);
      setAsking(false);
    }
  }
  useEffect(() => {
    if (asked) useUi.setState({ itemFocus: null });
  }, [asked]);
  const pick = (id: string | null) => {
    setSelId(id);
    setAsking(false);
  };
  // A snippet row's context menu: what its click and its editor offer (A-09).
  const menu = useItemMenu();
  const items = (id: string): MenuItem[] => [
    { id: "edit", label: "Edit…", onClick: () => pick(id) },
    {
      id: "delete",
      label: "Delete…",
      danger: true,
      sep: true,
      onClick: () => {
        setSelId(id);
        setAsking(true);
      },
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
          onDone={pick}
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
            pick(pending);
            setPending(null);
            return null;
          }}
          onClose={() => setPending(null)}
        />
      )}
    </div>
  );
}
