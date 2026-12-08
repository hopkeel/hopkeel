import { useEffect, useRef, useState } from "react";
import { commands, type VaultOverviewDto, type VaultSummaryDto } from "../../bindings";
import { Icon } from "../../app/icons";
import { errText, useHosts } from "../../state/hosts";
import { clearPagePrefs, takePagePrefs } from "../../state/pagePrefs";
import { requestEditor, useUi } from "../../state/ui";
import { Confirm } from "../hosts/common";

/** One thing a reset would lose once its 7 days are up (board SafetyResetConfirm). */
export type Loss = {
  readonly key: string;
  readonly name: string;
  readonly text: string;
  readonly act?: "backup" | "send";
  /** The vault couldn't be read: the list may be missing something. */
  readonly unknown?: boolean;
  readonly vaultId: string;
};

const changes = (n: number) => `${n} ${n === 1 ? "change that was" : "changes that were"} never sent`;

/** What only this computer holds: a personal vault with no repository, unsent changes, a team vault's last admin
 * device. Computed from the vaults' summaries and overviews. */
export function lossesOf(rows: readonly { s: VaultSummaryDto; o: VaultOverviewDto | null }[]): Loss[] {
  const out: Loss[] = [];
  for (const { s, o } of rows) {
    const personal = s.role === "owner";
    const name = personal ? "Personal vault" : s.name;
    if (personal && !s.remote)
      out.push({
        key: `${s.id}:only`,
        name,
        text: "has no repository. This computer holds its only copy: hosts, keys and passwords.",
        act: "backup",
        vaultId: s.id,
      });
    else if (!o)
      out.push({
        key: `${s.id}:unknown`,
        name,
        text: "couldn't be checked. It may hold changes that were never sent.",
        unknown: true,
        vaultId: s.id,
      });
    else if (o.unsynced > 0)
      out.push({ key: `${s.id}:unsent`, name, text: `has ${changes(o.unsynced)}.`, act: "send", vaultId: s.id });
    const adminDevices = o?.members.filter((m) => m.role === "admin").reduce((a, m) => a + m.devices, 0) ?? 0;
    if (s.role === "admin" && adminDevices === 1)
      out.push({
        key: `${s.id}:admin`,
        name,
        text: "has no other admin device. Nobody could add people or devices to it.",
        vaultId: s.id,
      });
  }
  return out;
}

const load = (vaults: readonly VaultSummaryDto[]) =>
  Promise.all(
    vaults.map((s) =>
      commands.vaultOverview(s.id).then(
        (o) => ({ s, o }),
        () => ({ s, o: null }),
      ),
    ),
  ).then(lossesOf);

/** The losses, loaded; null while loading. `again` reloads after a Send now. */
export function useLosses(): { losses: Loss[] | null; again: () => void } {
  const vaults = useHosts((s) => s.vaults);
  const [losses, setLosses] = useState<Loss[] | null>(null);
  useEffect(() => {
    let live = true;
    void load(vaults).then((l) => live && setLosses(l));
    return () => {
      live = false;
    };
  }, [vaults]);
  return { losses, again: () => void load(vaults).then(setLosses) };
}

/** Settings › General › Danger zone: Reset this computer (owner SS-R2, plan 0.2 T2). */
export function ResetSection() {
  const [open, setOpen] = useState(false);
  // "Pair this computer" (FirstRunNotMember, FirstRunVaultFound) lands here: shown, then the request is cleared.
  const wanted = useUi((s) => s.settingsFocus === "reset");
  const at = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!wanted) return;
    at.current?.scrollIntoView?.({ block: "center" });
    useUi.setState({ settingsFocus: null });
  }, [wanted]);
  return (
    <div className="set-danger" ref={at}>
      <h3>Danger zone</h3>
      <div className="set-row">
        <div className="set-text">
          <span className="set-label">Reset this computer</span>
          <span className="set-note">
            Sets Hopkeel aside on this computer, as if newly installed. Kept for 7 days, so you can undo it.
          </span>
        </div>
        <button type="button" className="btn btn-sm btn-danger" onClick={() => setOpen(true)}>
          Reset this computer…
        </button>
      </div>
      {open && <ResetDialog onClose={() => setOpen(false)} />}
    </div>
  );
}

function ResetDialog({ onClose }: Readonly<{ onClose: () => void }>) {
  const { losses, again } = useLosses();
  const [err, setErr] = useState<string | null>(null);
  return (
    <Confirm
      title="Reset this computer?"
      action="Reset this computer"
      typed="reset"
      ready={losses !== null}
      onClose={onClose}
      onConfirm={async () => {
        try {
          await commands.resetComputer(takePagePrefs());
        } catch (e) {
          // A failed move still locked the app (nothing was lost): show the lock screen, not a dead Settings page.
          const st = await commands.appStatus().catch(() => null);
          if (st !== "Unlocked") useUi.getState().onLocked();
          return errText(e);
        }
        clearPagePrefs();
        // Everything held in memory belongs to the data just set aside: start the page afresh.
        window.location.reload();
        return null;
      }}
      body={
        <>
          <p className="dim">
            Hopkeel sets aside everything it keeps here: vaults, keys and settings. They stay on this computer for 7
            days, and the first screen offers <b>Undo reset</b> until then. After that they're deleted. Your
            repositories and your other devices are not touched.
          </p>
          {losses === null && <p className="dim">Checking what only this computer holds…</p>}
          {losses?.length === 0 && <p className="reset-none">Nothing here is only on this computer.</p>}
          {losses && losses.length > 0 && (
            <>
              <p className="reset-lead">If you don't undo, this is lost:</p>
              <LossList losses={losses} onClose={onClose} again={again} onError={setErr} />
            </>
          )}
          {err && (
            <p role="alert" className="err">
              {err}
            </p>
          )}
        </>
      }
    />
  );
}

/** The losses with their fixes: Back up first… opens Back up to a repository, Send now syncs the vault. */
export function LossList({
  losses,
  onClose,
  again,
  onError,
}: Readonly<{ losses: readonly Loss[]; onClose: () => void; again: () => void; onError: (e: string | null) => void }>) {
  return (
    <ul className="reset-loss">
      {losses.map((l) => (
        <li key={l.key}>
          <Icon name="alert" />
          <span>
            <b>{l.name}</b> {l.text}
          </span>
          {l.act === "backup" && (
            <button
              type="button"
              className="link-btn"
              onClick={() => {
                onClose();
                requestEditor({ kind: "remote" });
              }}
            >
              Back up first…
            </button>
          )}
          {l.act === "send" && (
            <button
              type="button"
              className="link-btn"
              onClick={() =>
                void commands.syncNow(l.vaultId).then(
                  () => {
                    onError(null);
                    again();
                  },
                  (e: unknown) => onError(errText(e)),
                )
              }
            >
              Send now
            </button>
          )}
        </li>
      ))}
    </ul>
  );
}
