import { useEffect, useState } from "react";
import { commands, type SnippetDto } from "../../bindings";
import { useCreateTarget } from "../../state/hosts";
import { useSnippets } from "../../state/snippets";
import { Confirm, SavedIn } from "../hosts/common";
import { toast, toastFailed } from "../../app/toast";
import { SaveButton, useSave } from "../../app/useSave";

/** Create, edit or delete a snippet. `snippet` null is a new one; the parent keys this by snippet id. `asking`: the
 * delete confirm is open (the list's context menu opens it too). */
export function SnippetEditor({
  snippet,
  onDone,
  asking,
  setAsking,
  onDirty,
}: {
  snippet: SnippetDto | null;
  onDone: (id: string | null) => void;
  asking: boolean;
  setAsking: (asking: boolean) => void;
  /** Its unsaved name while the form differs from what was loaded, null otherwise (the parent asks before a switch). */
  onDirty?: (name: string | null) => void;
}) {
  const refresh = useSnippets((s) => s.refresh);
  const [label, setLabel] = useState(snippet?.label ?? "");
  const [body, setBody] = useState(snippet?.body ?? "");
  const dirty = label !== (snippet?.label ?? "") || body !== (snippet?.body ?? "");
  const name = snippet?.label ?? "the new snippet";
  useEffect(() => {
    onDirty?.(dirty ? name : null);
    return () => onDirty?.(null);
  }, [dirty, name, onDirty]);
  // The Snippets tab keeps this form mounted: while a new snippet is untouched it follows the open vault; from the
  // first edit it keeps the vault it had then, so a vault switch never moves typed work (R1 review F1, round 2 R1-1).
  const { id: createIn, block } = useCreateTarget(!snippet && !label && !body);
  const [err, setErr] = useState<string | null>(null);
  const save = useSave();
  async function run(f: () => Promise<string | null>, ok: string, fail: string) {
    setErr(null);
    try {
      const id = await f();
      toast(ok);
      onDone(id);
    } catch (e) {
      setErr(toastFailed(fail, e));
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
        void save.run(() =>
          run(
            () =>
              commands.saveSnippet({ id: snippet?.id ?? null, vault_id: snippet?.vault_id ?? createIn, label, body }),
            `Saved ${label}`,
            `Couldn't save ${label}`,
          ),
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
              await run(
                async () => (await commands.deleteSnippet(snippet.id), null),
                `Deleted ${snippet.label}`,
                `Couldn't delete ${snippet.label}`,
              );
              return null;
            }}
            onClose={() => setAsking(false)}
          />
        )}
        <SaveButton saving={save.saving} disabled={!snippet && !!block} title={(!snippet && block) || undefined}>
          {snippet ? "Save" : "Create snippet"}
        </SaveButton>
      </div>
    </form>
  );
}
