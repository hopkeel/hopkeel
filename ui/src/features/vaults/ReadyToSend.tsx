import { useCallback, useEffect, useState } from "react";
import { create } from "zustand";
import { commands, type ChangeDiffDto, type OutgoingDto } from "../../bindings";
import { errText, useHosts } from "../../state/hosts";
import { Confirm, Modal } from "../hosts/common";
import { FileCard } from "./changes/ChangeDiff";
import "./vaults.css";

/** The vault whose Ready to send sheet is open (owner R2 E). */
export const useSendSheet = create<{ open: string | null }>(() => ({ open: null }));
export const openSendSheet = (vaultId: string) => useSendSheet.setState({ open: vaultId });
const closeSheet = () => useSendSheet.setState({ open: null });

const changes = (n: number) => `${n} ${n === 1 ? "change" : "changes"}`;

/** One waiting change: its words, then View diff / Discard / Send (a later row's Send takes the ones above it too). */
function Row({
  vaultId,
  o,
  above,
  busy,
  onSend,
  onDiscard,
}: Readonly<{
  vaultId: string;
  o: OutgoingDto;
  above: number;
  /** A send runs: Send and Discard wait for it. */
  busy: boolean;
  onSend: () => void;
  onDiscard: () => void;
}>) {
  const [diff, setDiff] = useState<ChangeDiffDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const toggle = () => {
    if (diff) return setDiff(null);
    commands.changeDiff(vaultId, o.id).then(setDiff, (e: unknown) => setErr(errText(e)));
  };
  return (
    <li className="rs-row">
      <span className="rs-text">{o.text}</span>
      {o.detail && <span className="dim small">{o.detail}</span>}
      <span className="rs-acts">
        <button
          type="button"
          className="btn btn-sm"
          aria-expanded={!!diff}
          aria-label={`View diff ${o.text}`}
          onClick={toggle}
        >
          View diff
        </button>
        <button
          type="button"
          className="btn btn-sm"
          aria-label={`Discard ${o.text}`}
          disabled={busy}
          onClick={onDiscard}
        >
          Discard
        </button>
        <button
          type="button"
          className="btn btn-sm"
          aria-label={above ? `Send ${o.text} and ${changes(above)} above it` : `Send ${o.text}`}
          title={above ? `Also sends the ${changes(above)} above it` : undefined}
          disabled={busy}
          onClick={onSend}
        >
          Send
        </button>
      </span>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      {diff?.files.map((f) => (
        <FileCard
          key={f.path}
          f={f}
          base={diff.parents[0]?.short ?? "—"}
          incoming={diff.change.short}
          labels={["Before", "Yours"]}
        />
      ))}
    </li>
  );
}

/** Ready to send: what waits on this device, in plain words; nothing leaves until sent. Mount once (SyncHost). */
export function ReadyToSend() {
  const open = useSendSheet((s) => s.open);
  // Keyed: each vault's sheet starts afresh (R-03).
  return open ? <Sheet key={open} vaultId={open} /> : null;
}

function Sheet({ vaultId }: Readonly<{ vaultId: string }>) {
  const name = useHosts((s) => s.vaults.find((v) => v.id === vaultId)?.name ?? "");
  const refresh = useHosts((s) => s.refresh);
  const [rows, setRows] = useState<readonly OutgoingDto[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [discard, setDiscard] = useState<{ o: OutgoingDto; n: number } | null>(null);
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState("");
  const load = useCallback(
    () =>
      commands.readyToSend(vaultId).then(
        (r) => setRows(r),
        (e: unknown) => setErr(errText(e)),
      ),
    [vaultId],
  );
  useEffect(() => void load(), [load]);
  async function send(upto: string) {
    setBusy(true);
    setErr(null);
    setSent("");
    try {
      const state = await commands.sendChanges(vaultId, upto);
      // Nothing goes out past an unverified change: say where the sent ones wait (owner R2, A-05).
      if (state.type === "WaitingForReview") setSent("Sent. It goes out once the review in Changes clears.");
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
    await Promise.all([load(), refresh()]);
  }
  const last = rows?.[rows.length - 1];
  return (
    <Modal title="Ready to send" wide onClose={closeSheet}>
      <p className="hint dim small saved-in">In {name}</p>
      <p>Nothing leaves this device until you send it.</p>
      {/* Always mounted, so what a Send did is announced (A-05). */}
      <p role="status" className="dim small" data-testid="send-status">
        {sent}
      </p>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      {rows && rows.length === 0 && <p className="dim">Nothing is waiting to be sent.</p>}
      {rows && rows.length > 0 && (
        <ul className="rs-list" aria-label="Changes ready to send" aria-busy={busy || undefined}>
          {rows.map((o, i) => (
            <Row
              key={o.id}
              vaultId={vaultId}
              o={o}
              above={i}
              busy={busy}
              onSend={() => void send(o.id)}
              onDiscard={() => setDiscard({ o, n: rows.length - i })}
            />
          ))}
        </ul>
      )}
      <div className="dlg-actions">
        <button type="button" className="btn" onClick={closeSheet}>
          Close
        </button>
        {last && (
          <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void send(last.id)}>
            Send all {rows.length}
          </button>
        )}
      </div>
      {discard && (
        <Confirm
          title={`Discard ${changes(discard.n)} on this computer?`}
          body={
            discard.n > 1
              ? `${discard.o.text}, and the ${changes(discard.n - 1)} made after it, are removed from your vault. A recovery copy stays on this computer.`
              : `${discard.o.text} is removed from your vault. A recovery copy stays on this computer.`
          }
          action="Discard"
          onClose={() => setDiscard(null)}
          onConfirm={async () => {
            try {
              await commands.discardWaiting(vaultId, discard.o.id);
            } catch (e) {
              return errText(e);
            }
            await Promise.all([load(), refresh()]);
            return null;
          }}
        />
      )}
    </Modal>
  );
}
