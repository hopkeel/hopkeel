import { useEffect, useRef, useState } from "react";
import {
  commands,
  type KeyType,
  type RotationItemDto,
  type RotationListDto,
  type VaultSummaryDto,
} from "../../../bindings";
import { useHosts } from "../../../state/hosts";
import { oneLine, toast, toastFailed } from "../../../app/toast";
import { Modal, isKeyType } from "../../hosts/common";
import { StepTable, stepText, useKeySteps } from "../../hosts/keySteps";

const hostsText = (n: number) => (n === 1 ? "the host" : `the ${n} hosts`);
const hostCount = (n: number) => `${n} host${n === 1 ? "" : "s"}`;

type Phase = "form" | "adding" | "added" | "removing";

/** Credentials to rotate › Rotate now (M3Rotation): the M2 rotation in three steps. The new key goes on every host and
 * is tested, then it is shared (one change, sent like any other), and only then the old key comes off: now, or Later
 * from the same list (the item stays open until it is off). */
export function RotateFromList({
  vault,
  list,
  item,
  onClose,
}: Readonly<{ vault: VaultSummaryDto; list: RotationListDto; item: RotationItemDto; onClose: () => void }>) {
  const [phase, setPhase] = useState<Phase>(item.replaced ? "added" : "form");
  const [label, setLabel] = useState(() => `${item.label}-${new Date().getFullYear()}`);
  const [type, setType] = useState<KeyType>("ed25519");
  const [passphrase, setPassphrase] = useState("");
  const refresh = () => void useHosts.getState().refresh();
  const add = useKeySteps(refresh);
  const remove = useKeySteps(refresh);
  const n = add.rows?.length || item.hosts;
  const addRows = add.rows ?? [];
  const added = phase !== "form" && !add.running && addRows.every((r) => r.step.type === "Switched");
  const removeRows = remove.rows ?? [];
  const removed =
    phase === "removing" && !remove.running && removeRows.every((r) => r.step.type === "Rotated") && !remove.err;
  // Moving to step 3 only once step 1 and 2 ended well (every host switched; a run with no host at all, too).
  if (phase === "adding" && !add.running && add.rows !== null && added) setPhase("added");
  const running = add.running || remove.running;
  // The removal's outcome, once per run, when its last host has answered.
  const oldKey = `the old key of ${item.label}`;
  const told = useRef(false);
  const removeEnded = phase === "removing" && !remove.running && remove.rows !== null;
  useEffect(() => {
    if (!removeEnded) {
      told.current = false;
      return;
    }
    if (told.current) return;
    told.current = true;
    const bad = remove.rows?.find((r) => r.step.type !== "Rotated");
    if (removed) toast(`Removed ${oldKey}`);
    else toast(`Couldn't remove ${oldKey}: ${oneLine(remove.err ?? (bad ? stepText(bad.step) : ""))}`, true);
  }, [removeEnded, removed, remove.rows, remove.err, oldKey]);
  const busy = running && !(add.closable && remove.closable);

  const step = (state: "done" | "now" | "todo", num: number, title: string, sub: string) => (
    <li className="m-rs" data-state={state}>
      <span className="m-rs-b" aria-hidden="true">
        {state === "done" ? "✓" : num}
      </span>
      <span className="m-rs-t">
        <b>{title}</b>
        <span>{sub}</span>
      </span>
      <span className="v-sronly">{state === "done" ? "Done" : state === "now" ? "Now" : "Not yet"}</span>
    </li>
  );
  const s1 = phase === "form" || phase === "adding" ? "now" : "done";
  const s3 = removed ? "done" : phase === "added" || phase === "removing" ? "now" : "todo";
  return (
    <Modal title={`Rotate ${item.label}`} onClose={() => !busy && onClose()}>
      <ol className="m-rsl" aria-label="Steps">
        {step(
          s1,
          1,
          s1 === "done" ? `Added the new key to ${hostCount(n)}` : `Add the new key to ${hostsText(n)}`,
          "Each one tested with the new key.",
        )}
        {step(
          s1 === "done" ? "done" : "todo",
          2,
          s1 === "done" ? "Shared with the team" : "Share it with the team",
          "Waiting in the Sync center until you send it. Teammates' apps pick it up in the background.",
        )}
        {step(
          s3,
          3,
          s3 === "done" ? `Removed the old key from ${hostCount(n)}` : `Remove the old key from ${hostsText(n)}`,
          s3 === "done"
            ? `${list.name}'s copy no longer signs in there.`
            : `Do this soon: ${list.name} still has the old key.`,
        )}
      </ol>
      {phase === "form" && (
        <form
          className="editor"
          onSubmit={(e) => {
            e.preventDefault();
            setPhase("adding");
            const p = passphrase || null;
            void add
              .start((ch) =>
                commands.rotateKey(
                  item.key_id ?? "",
                  { label: label.trim(), key_type: type, passphrase: p },
                  list.removal,
                  ch,
                ),
              )
              .then((ok) => (ok ? setPassphrase("") : setPhase("form")));
          }}
        >
          <label>
            New key name
            <input required value={label} onChange={(e) => setLabel(e.target.value)} />
          </label>
          <label>
            Key type
            <select value={type} onChange={(e) => isKeyType(e.target.value) && setType(e.target.value)}>
              <option value="ed25519">Ed25519 (recommended)</option>
              <option value="rsa4096">RSA 4096</option>
              <option value="ecdsa256">ECDSA P-256</option>
            </select>
          </label>
          <label>
            Passphrase (optional)
            <input
              type="password"
              autoComplete="new-password"
              value={passphrase}
              onChange={(e) => setPassphrase(e.target.value)}
            />
          </label>
          {add.err && (
            <p role="alert" className="err">
              {add.err}
            </p>
          )}
          <div className="dlg-actions">
            <button type="button" className="btn" onClick={onClose}>
              Cancel
            </button>
            <button type="submit" className="btn btn-primary" disabled={!label.trim()}>
              Add the new key
            </button>
          </div>
        </form>
      )}
      {phase === "adding" && <StepTable rows={addRows} rotation />}
      {phase === "removing" && <StepTable rows={removeRows} />}
      {remove.err && (
        <p role="alert" className="err">
          {remove.err}
        </p>
      )}
      {phase !== "form" && (
        <>
          <p className="m-rs-note">Open sessions stay connected. SSH only checks the key when connecting.</p>
          <div className="dlg-actions">
            {running && (
              <button type="button" className="btn" onClick={running && add.running ? add.cancel : remove.cancel}>
                Cancel
              </button>
            )}
            {phase === "added" && (
              <>
                <button type="button" className="btn" onClick={onClose}>
                  Later
                </button>
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => {
                    setPhase("removing");
                    void remove
                      .start((ch) =>
                        // A refused start never runs: its failure is toasted here, the run's outcome above.
                        commands.removeOldKey(vault.id, list.removal, item.secret, ch).catch((e: unknown) => {
                          toastFailed(`Couldn't remove ${oldKey}`, e);
                          throw e;
                        }),
                      )
                      .then((ok) => ok || setPhase("added"));
                  }}
                >
                  Remove old key now
                </button>
              </>
            )}
            {((phase === "adding" && !add.running) || (phase === "removing" && !remove.running)) && (
              <button type="button" className={removed ? "btn btn-primary" : "btn"} onClick={onClose}>
                {removed ? "Done" : "Close"}
              </button>
            )}
          </div>
        </>
      )}
    </Modal>
  );
}
