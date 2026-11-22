import { useRef, useState, type ReactNode } from "react";
import { commands, type FirstSecretDto } from "../../bindings";
import { Modal } from "../hosts/common";

/** What the person chose in the first-secret confirm. */
export type FirstSecretAnswer = "save" | "personal" | "cancel";

/** "Encrypted for Priya, Marco, Ben and you." from the names the team's verified policy gives (null: none can be). */
export function encryptedFor(names: readonly string[] | null): string {
  if (!names) return "Who else can open it can't be listed here: it follows who reads the hosts that use it.";
  return names.length === 0 ? "Encrypted for you." : `Encrypted for ${names.join(", ")} and you.`;
}

type Pending = { dto: FirstSecretDto; name: string; personal: boolean; done: (a: FirstSecretAnswer) => void };

/**
 * The first-secret confirm (owner R2 D2): before the first key or password goes into a team vault on this device, a
 * small factual question naming who can open it. `ask` resolves at once with "save" when there is nothing to ask;
 * `confirmed` records the answer once the save after Save succeeded. Render `dialog`.
 */
export function useFirstSecret(): {
  ask: (
    vaultId: string,
    name: string,
    folder?: readonly string[],
    personal?: boolean,
    named?: boolean,
  ) => Promise<FirstSecretAnswer>;
  confirmed: (vaultId: string) => void;
  dialog: ReactNode;
} {
  const [pending, setPending] = useState<Pending | null>(null);
  // A ref: the save that follows reads it in the same handler, before any re-render.
  const asked = useRef(false);
  /** `personal`: offer "Keep it in Personal instead" (not for something that already lives in the team vault).
   * `named`: false for a secret of something hosts may already use: they widen who reads it, so no one is named. */
  async function ask(
    vaultId: string,
    name: string,
    folder?: readonly string[],
    personal = true,
    named = true,
  ): Promise<FirstSecretAnswer> {
    // A question that can't be built (the vault is syncing, or gone) rejects: the caller stops rather than skip it.
    const dto = await commands.firstSecret(vaultId, folder ? [...folder] : null);
    if (!dto) return "save";
    const shown = named ? dto : { ...dto, names: null };
    return new Promise((resolve) =>
      setPending({
        dto: shown,
        name,
        personal,
        done: (a) => {
          setPending(null);
          asked.current = a === "save";
          resolve(a);
        },
      }),
    );
  }
  const confirmed = (vaultId: string) => {
    if (!asked.current) return;
    asked.current = false;
    // Best effort: unrecorded, the confirm only asks once more next time.
    void commands.firstSecretDone(vaultId).catch(() => {});
  };
  const dialog = pending && (
    <Modal title={`Save ${pending.name} in ${pending.dto.vault}?`} onClose={() => pending.done("cancel")}>
      <p>{encryptedFor(pending.dto.names)}</p>
      <p className="dim small">
        Asked once on this device, for the first secret in this vault. To save in another vault, switch to it first.
      </p>
      <div className="dlg-actions">
        <button type="button" className="btn" onClick={() => pending.done("cancel")}>
          Cancel
        </button>
        {pending.personal && (
          <button type="button" className="btn" onClick={() => pending.done("personal")}>
            Keep it in Personal instead
          </button>
        )}
        <button type="button" className="btn btn-primary" autoFocus onClick={() => pending.done("save")}>
          Save
        </button>
      </div>
    </Modal>
  );
  return { ask, confirmed, dialog };
}
