import type { DeviceDto, Recovered } from "../../bindings";
import { Icon } from "../../app/icons";
import { andList } from "../settings/DeviceDialogs";
import { TypedField, useTyped } from "../hosts/common";
import { GateMark } from "./GateMark";

const day = (secs: number) =>
  secs ? new Date(secs * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric" }) : null;
export const OFFLINE_LOSS =
  "You're offline: changes the lost devices synced and this computer never saw stay only on the remote, and are replaced.";

/** M3Recovery 1: shown once the key is accepted, before anything changes. Nothing is lost if one still works. */
export function AskOtherDevice({
  devices,
  onPair,
  onNone,
}: Readonly<{ devices: readonly DeviceDto[]; onPair: () => void; onNone: () => void }>) {
  return (
    <section className="card" aria-labelledby="rec-ask-h">
      <h1 id="rec-ask-h">Does any other device still work?</h1>
      <p>If one of these still works, pair this computer from it instead — nothing is lost.</p>
      <ul className="rec-devs" aria-label="Your other devices">
        {devices.map((d) => (
          <li key={d.id}>
            <Icon name="lock" />
            <span>{d.name}</span>
            {day(d.added) && <span className="dim small">Added {day(d.added)}</span>}
          </li>
        ))}
      </ul>
      <div className="row rec-end">
        <button className="btn" type="button" onClick={onPair}>
          Pair from another device
        </button>
        <button className="btn btn-primary" type="button" autoFocus onClick={onNone}>
          None of them work
        </button>
      </div>
    </section>
  );
}

/** "Pair from another device": nothing changed here. */
export function UseOtherDevice({ devices, onBack }: Readonly<{ devices: readonly DeviceDto[]; onBack: () => void }>) {
  return (
    <section className="card" aria-labelledby="rec-other-h">
      <h1 id="rec-other-h">Use {andList(devices.map((d) => d.name)) || "your other device"}</h1>
      <p role="status">
        Nothing changed on this computer. Unlock Hopkeel on a device that still works: your vault is there. From it,
        Settings › Devices › Add device approves a new computer.
      </p>
      <button className="btn btn-primary" type="button" autoFocus onClick={onBack}>
        Back
      </button>
    </section>
  );
}

/** SS-R1: the personal vault has no name the person picked, so the words typed are the action's. */
const START_AGAIN_WORD = "start again";

/** M3Recovery 2a, 2b: the personal vault starts again here. Offline (as far as this computer knows) adds the loss. */
export function ConfirmReplace({
  devices,
  offline,
  busy,
  err,
  onCancel,
  onReplace,
}: Readonly<{
  devices: readonly DeviceDto[];
  offline: boolean;
  busy: boolean;
  err: string | null;
  onCancel: () => void;
  onReplace: () => void;
}>) {
  const names = devices.map((d) => d.name);
  const typed = useTyped(START_AGAIN_WORD);
  return (
    <section className="card" aria-labelledby="rec-conf-h">
      <h1 id="rec-conf-h">Start your personal vault again on this computer?</h1>
      <ul className="rec-list">
        <li>
          This computer becomes your only device.
          {names.length > 0 && ` ${andList(names)} ${names.length === 1 ? "is" : "are"} removed.`}
        </li>
        <li>Your hosts and secrets stay; secrets are re-encrypted for this computer.</li>
        <li>The vault's history on its remote is replaced. A copy of the old history stays on this computer.</li>
      </ul>
      {offline && (
        <p className="v-note warn m-note">
          <Icon name="alert" />
          <span>{OFFLINE_LOSS}</span>
        </p>
      )}
      <TypedField name={START_AGAIN_WORD} value={typed.value} onChange={typed.setValue} disabled={busy} />
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className="row rec-end">
        <button className="btn" type="button" autoFocus onClick={onCancel}>
          Cancel
        </button>
        <button className="btn btn-danger" type="button" disabled={busy || !typed.ok} onClick={onReplace}>
          {busy ? "Replacing…" : "Replace history"}
        </button>
      </div>
    </section>
  );
}

/** After recovery: what changed beyond the passphrase, then on to the app. */
export function RecoverDone({ r, onContinue }: Readonly<{ r: Recovered; onContinue: () => void }>) {
  return (
    <section className="card" aria-labelledby="recover-done-h">
      <GateMark busy={false} />
      <h1 id="recover-done-h">Passphrase reset</h1>
      <p role="status">
        Your personal vault started again on this computer.
        {r.two_step_turned_off && " Two-step unlock was turned off by recovery. Turn it on again in Settings."}
      </p>
      {r.remote_not_reached && (
        <p className="v-note warn m-note">
          <Icon name="alert" />
          <span>
            Hopkeel couldn't reach your remote first: changes the lost devices synced there stay only on the remote, and
            are replaced when you send this computer's version.
          </span>
        </p>
      )}
      {r.two_step_cleanup_failed && (
        <p role="alert" className="err">
          Hopkeel could not remove the old two-step data. If the next unlock reports it as damaged, use your recovery
          key again.
        </p>
      )}
      <button className="btn btn-primary" autoFocus onClick={onContinue}>
        Continue
      </button>
    </section>
  );
}
