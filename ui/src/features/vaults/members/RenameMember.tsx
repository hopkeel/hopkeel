import { useState, type FormEvent } from "react";
import { commands, type MemberRowDto } from "../../../bindings";
import { errText } from "../../../state/hosts";
import { Modal } from "../../hosts/common";

/** Rename… on a person's ⋯ menu (owner T9e, board UsabilityRenameMember): admins only. The name can't be empty or
 * another member's (checked here as you type, and again in the core). */
export function RenameMember({
  vaultId,
  vaultName,
  person,
  members,
  onClose,
  onDone,
}: Readonly<{
  vaultId: string;
  vaultName: string;
  person: MemberRowDto;
  members: readonly MemberRowDto[];
  onClose: () => void;
  onDone: () => void;
}>) {
  const [name, setName] = useState(person.name);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const typed = name.trim();
  const taken = members.find((m) => m.id !== person.id && m.name.trim().toLowerCase() === typed.toLowerCase());
  const ready = !!typed && !taken && typed !== person.name && !busy;
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!ready) return;
    setBusy(true);
    setErr(null);
    try {
      await commands.renameMember(vaultId, person.id, typed);
      onDone();
      onClose();
    } catch (x) {
      setErr(errText(x));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Modal title={`Rename ${person.name}`} onClose={onClose}>
      <form className="dv-form" onSubmit={(e) => void submit(e)}>
        <label>
          Name
          <input value={name} autoFocus onChange={(e) => setName(e.target.value)} aria-describedby="rn-note" />
        </label>
        <span id="rn-note" className="dim small">
          Everyone in {vaultName} sees the new name, in this list and in the history. A name can't be empty or the same
          as someone else's here.
        </span>
        {taken && (
          <p role="alert" className="err">
            {taken.name} is already in {vaultName}. Pick another name.
          </p>
        )}
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={!ready}>
            Rename
          </button>
        </div>
      </form>
    </Modal>
  );
}
