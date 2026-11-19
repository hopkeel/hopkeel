import { useEffect, useState } from "react";
import { useSnippets } from "../../state/snippets";
import "../hosts/hosts.css";
import { SnippetEditor } from "./SnippetEditor";
import { Icon } from "../../app/icons";

/** Snippets tool tab: list on the left, editor on the right (same layout as the Keychain). */
export function SnippetsTab() {
  const snippets = useSnippets((s) => s.snippets);
  const refresh = useSnippets((s) => s.refresh);
  const [selId, setSelId] = useState<string | null>(null);
  useEffect(() => void refresh(), [refresh]);
  const sel = snippets.find((s) => s.id === selId) ?? null;
  return (
    <div className="keychain">
      <header className="kc-head">
        <h1>Snippets</h1>
      </header>
      <div className="kc-ids">
        <div className="kc-list">
          <button className="btn btn-sm btn-primary" onClick={() => setSelId(null)}>
            <Icon name="add" />
            New snippet
          </button>
          {snippets.length === 0 && (
            <p className="dim">Save a command once, then run it in any terminal from the command palette.</p>
          )}
          <ul aria-label="Snippets">
            {snippets.map((s) => (
              <li key={s.id}>
                <button className="kc-item" aria-current={selId === s.id || undefined} onClick={() => setSelId(s.id)}>
                  <b>{s.label}</b>
                </button>
              </li>
            ))}
          </ul>
        </div>
        <SnippetEditor key={sel?.id ?? "new"} snippet={sel} onDone={setSelId} />
      </div>
    </div>
  );
}
