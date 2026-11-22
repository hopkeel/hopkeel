import { useState } from "react";
import { commands, type ViewForm } from "../../bindings";
import { mutate, useCreateTarget, useHosts } from "../../state/hosts";
import { Confirm, Modal, SavedIn } from "./common";
import { matchesView, parseViewQuery } from "./viewQuery";

/** Create or edit a saved view (virtual folder). */
export function ViewEditor({
  view,
  connected,
  onClose,
  onSaved,
}: {
  view: ViewForm | null;
  connected: Set<string>;
  onClose: () => void;
  onSaved: (id: string | null) => void;
}) {
  const hosts = useHosts((s) => s.hosts);
  const vault = useHosts((s) => s.vault);
  // Taken when the dialog opened: a vault switch meanwhile never moves the save (owner R1 review F1).
  const { id: createIn, block } = useCreateTarget();
  const [label, setLabel] = useState(view?.label ?? "");
  const [query, setQuery] = useState(view?.query ?? "");
  const [err, setErr] = useState<string | null>(null);
  const [del, setDel] = useState(false);
  const viewId = view?.id;
  const q = parseViewQuery(query);
  const n = hosts.filter((h) => matchesView(h, q, { connected, vault: vault?.name })).length;

  async function save() {
    let id: string | null = null;
    const e = await mutate(async () => {
      id = await commands.saveView({
        id: view?.id ?? null,
        vault_id: view?.vault_id ?? createIn,
        label,
        query,
      });
    });
    if (e) {
      setErr(e);
    } else {
      onSaved(id);
      onClose();
    }
  }

  return (
    <Modal title={view ? `Edit view ${view.label}` : "New view"} onClose={onClose}>
      <form
        className="editor"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        <label>
          Name
          <input required value={label} onChange={(e) => setLabel(e.target.value)} />
        </label>
        <label>
          Query
          <input
            required
            className="mono"
            value={query}
            placeholder="#postgres folder:prod is:connected"
            aria-describedby="vq-help"
            onChange={(e) => setQuery(e.target.value)}
          />
        </label>
        <p id="vq-help" className="dim small">
          Terms are ANDed: <code>#tag</code>, <code>vault:name</code>, <code>folder:path</code>,{" "}
          <code>is:connected</code>, or words matched against name and address.
        </p>
        <p role="status">
          {n} {n === 1 ? "host matches" : "hosts match"}
        </p>
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <div className="dlg-actions">
          {view?.id && (
            <button type="button" className="btn btn-danger" onClick={() => setDel(true)}>
              Delete view
            </button>
          )}
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <SavedIn id={view ? null : createIn} />
          <button
            type="submit"
            className="btn btn-primary"
            disabled={!view && !!block}
            title={(!view && block) || undefined}
          >
            Save
          </button>
        </div>
      </form>
      {del && viewId && (
        <Confirm
          title={`Delete view ${view.label}?`}
          body="Only the view is removed; its hosts stay where they are."
          action="Delete view"
          onClose={() => setDel(false)}
          onConfirm={async () => {
            const e = await mutate(() => commands.deleteView(viewId));
            if (!e) {
              onSaved(null);
              onClose();
            }
            return e;
          }}
        />
      )}
    </Modal>
  );
}
