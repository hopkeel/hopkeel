import { useEffect, useState } from "react";
import { commands, type MemberRowDto, type RemovedDto, type VaultSummaryDto } from "../../../bindings";
import { errText } from "../../../state/hosts";
import { toast, toastFailed } from "../../../app/toast";
import { Confirm } from "../../hosts/common";
import { Callout } from "../../../app/Callout";

/** How many rotation rows show before "and N more." (as the re-encryption card). */
const SHOWN = 3;

/** Remove from vault… (M3Members D): what is re-encrypted, and what they keep (git history) and should be rotated,
 * by label and kind only. Core figures it before anything changes. */
export function RemovePerson({
  vault,
  person,
  onClose,
  onRemoved,
}: Readonly<{ vault: VaultSummaryDto; person: MemberRowDto; onClose: () => void; onRemoved: () => void }>) {
  const [plan, setPlan] = useState<RemovedDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    commands.previewRemove(vault.id, person.id).then(
      (p) => live && setPlan(p),
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
  }, [vault.id, person.id]);
  const who = person.name;
  const n = plan?.secrets ?? 0;
  const rotate = plan?.rotate ?? [];
  return (
    <Confirm
      title={`Remove ${who} from ${vault.name}?`}
      action={`Remove ${who}`}
      typed={who}
      ready={!!plan}
      body={
        <>
          {err && (
            <p role="alert" className="err">
              {err}
            </p>
          )}
          {!plan && !err && <p className="dim">Working out what {who} could read…</p>}
          {plan && (
            <p>
              {who}'s {person.devices === 1 ? "device leaves" : "devices leave"} the member list
              {n > 0
                ? ` and the ${n} ${n === 1 ? "secret" : "secrets"} ${who} could read are re-encrypted without them, in the same signed change.`
                : ", in one signed change. Nothing needs re-encrypting."}
            </p>
          )}
          {plan && (
            <Callout as="div" tone="warn" icon="alert" className="m-rot">
              <div>
                {who} keeps every secret they could read until now: git history has the old versions. Removing them
                doesn't take that back.
                {rotate.length > 0 && (
                  <>
                    {" "}
                    Rotate these {rotate.length} {rotate.length === 1 ? "credential" : "credentials"} after removing{" "}
                    {who}:
                    <ul>
                      {rotate.slice(0, SHOWN).map((r) => (
                        <li key={r.secret} className="mono">
                          {r.label} · {r.kind}
                        </li>
                      ))}
                    </ul>
                    {rotate.length > SHOWN && <span>and {rotate.length - SHOWN} more.</span>}
                  </>
                )}
              </div>
            </Callout>
          )}
        </>
      }
      onClose={onClose}
      onConfirm={async () => {
        try {
          await commands.removePerson(vault.id, person.id);
        } catch (e) {
          return toastFailed(`Couldn't remove ${who}`, e);
        }
        toast(`Removed ${who}`);
        onRemoved();
        return null;
      }}
    />
  );
}
