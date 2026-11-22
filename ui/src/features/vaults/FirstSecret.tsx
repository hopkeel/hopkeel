import { useRef, useState, type ReactNode } from "react";
import { commands, type EnvVar, type FirstSecretDto, type ProxyForm } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { Modal } from "../hosts/common";

/** What the person chose in the first-secret confirm. */
export type FirstSecretAnswer = "save" | "personal" | "cancel";

/**
 * "Encrypted for Priya, Marco, Ben and you." from the names the team's verified policy gives. Null names say why no one
 * is named, truly: the vault's members can't be confirmed yet, or ("used") something already uses the secret, which
 * widens who reads it.
 */
export function encryptedFor(names: readonly string[] | null, why?: "used"): string {
  if (!names)
    return why === "used"
      ? "Who else can open it can't be listed here: it follows who reads the hosts that use it."
      : "Hopkeel can't confirm this vault's members yet; it will be encrypted for them once it can.";
  return names.length === 0 ? "Encrypted for you." : `Encrypted for ${names.join(", ")} and you.`;
}

/** Whether a host or folder form carries a secret the person typed (a sealed value, a proxy password). */
export function hasNewSecrets(form: {
  readonly env?: Readonly<Record<string, EnvVar>> | null;
  readonly proxy?: ProxyForm | null;
}): boolean {
  return Object.values(form.env ?? {}).some((v) => v.sealed && !!v.value) || !!form.proxy?.password;
}

/** How to ask: where the secret goes, and what may be offered. */
export type AskFor = {
  vaultId: string;
  /** What is being saved, as the title names it ("Save <name> in <vault>?"). */
  name: string;
  /** A host's folder: its readers can open the secret too. */
  folder?: readonly string[];
  /** Offer "Keep it in Personal instead" (not for something that already lives in the vault). */
  personal?: boolean;
  /** Something may already use it (a saved identity): no one is named. */
  used?: boolean;
};

type Pending = { dto: FirstSecretDto; at: AskFor; done: (a: FirstSecretAnswer) => void };

/**
 * The first-secret confirm (owner R2 D2), the one path every secret save in a team vault takes: before the first key,
 * password or secret goes into a team vault on this device, a small factual question naming who can open it. `ask`
 * resolves at once with "save" when there is nothing to ask (Personal, or answered before); `confirmed` records the
 * answer once the save after Save succeeded. Render `dialog`.
 */
export function useFirstSecret(): {
  ask: (at: AskFor) => Promise<FirstSecretAnswer>;
  confirmed: (vaultId: string) => void;
  dialog: ReactNode;
} {
  const [pending, setPending] = useState<Pending | null>(null);
  // A ref: the save that follows reads it in the same handler, before any re-render.
  const asked = useRef(false);
  async function ask(at: AskFor): Promise<FirstSecretAnswer> {
    if (at.vaultId === useHosts.getState().vault?.id) return "save";
    // A question that can't be built (the vault is syncing, or gone) rejects: the caller stops rather than skip it.
    const dto = await commands.firstSecret(at.vaultId, at.folder ? [...at.folder] : null);
    if (!dto) return "save";
    const shown = at.used ? { ...dto, names: null } : dto;
    return new Promise((resolve) =>
      setPending({
        dto: shown,
        at,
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
    <Modal title={`Save ${pending.at.name} in ${pending.dto.vault}?`} onClose={() => pending.done("cancel")}>
      <p>{encryptedFor(pending.dto.names, pending.at.used ? "used" : undefined)}</p>
      <p className="dim small">
        Asked once on this device, for the first secret in this vault. To save in another vault, switch to it first.
      </p>
      <div className="dlg-actions">
        <button type="button" className="btn" onClick={() => pending.done("cancel")}>
          Cancel
        </button>
        {pending.at.personal !== false && (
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
