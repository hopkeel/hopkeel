import { useState } from "react";
import { commands, type SnippetDto } from "../../bindings";
import { errText, useCreateTarget } from "../../state/hosts";
import { useSnippets } from "../../state/snippets";
import { Confirm, SavedIn } from "../hosts/common";

/** Create, edit or delete a snippet. `snippet` null is a new one; the parent keys this by snippet id. `asking`: the
 * delete confirm is open (the list's context menu opens it too). */
export function SnippetEditor({
  snippet,
  onDone,
  asking,
  setAsking,
}: {
  snippet: SnippetDto | null;
  onDone: (id: string | null) => void;
  asking: boolean;
  setAsking: (asking: boolean) => void;
}) {
  const refresh = useSnippets((s) => s.refresh);
  // Taken when the editor opened: a vault switch meanwhile never moves the save (owner R1 review F1).
  const { id: createIn, block } = useCreateTarget();
  const [label, setLabel] = useState(snippet?.label ?? "");
  const [body, setBody] = useState(snippet?.body ?? "");
  const [err, setErr] = useState<string | null>(null);
  async function run(f: () => Promise<string | null>) {
    setErr(null);
    try {
      onDone(await f());
    } catch (e) {
      setErr(errText(e));
    } finally {
      await refresh();
    }
  }
  return (
    <form
      className="editor"
      aria-label={snippet ? `Edit snippet ${snippet.label}` : "New snippet"}
      onSubmit={(e) => {
        e.preventDefault();
        void run(() =>
          commands.saveSnippet({ id: snippet?.id ?? null, vault_id: snippet?.vault_id ?? createIn, label, body }),
        );
      }}
    >
      <h2>{snippet ? snippet.label : "New snippet"}</h2>
      <SavedIn id={snippet ? snippet.vault_id : createIn} />
      <label>
        Name
        <input required maxLength={80} value={label} onChange={(e) => setLabel(e.target.value)} />
      </label>
      <label>
        Text
        <textarea
          required
          rows={8}
          className="mono"
          spellCheck={false}
          value={body}
          onChange={(e) => setBody(e.target.value)}
        />
      </label>
      <p className="dim">
        Use {"{{name}}"} or {"{{name:default}}"} for values asked when you run it. It is typed into the terminal without
        pressing Enter unless the text ends with a new line.
      </p>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className="dlg-actions">
        {snippet && (
          <button type="button" className="btn" onClick={() => setAsking(true)}>
            Delete
          </button>
        )}
        {snippet && asking && (
          <Confirm
            title={`Delete snippet ${snippet.label}?`}
            action="Delete"
            onConfirm={async () => {
              // run shows a refusal in the editor; the dialog closes either way.
              await run(async () => (await commands.deleteSnippet(snippet.id), null));
              return null;
            }}
            onClose={() => setAsking(false)}
          />
        )}
        <button
          type="submit"
          className="btn btn-primary"
          disabled={!snippet && !!block}
          title={(!snippet && block) || undefined}
        >
          {snippet ? "Save" : "Create snippet"}
        </button>
      </div>
    </form>
  );
}
