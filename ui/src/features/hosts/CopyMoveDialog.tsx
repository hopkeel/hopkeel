import { useState } from "react";
import { commands, type HostSummary, type PendingMoveDto } from "../../bindings";
import { isAppError } from "../../app/guards";
import { errText, teamIds, useHosts } from "../../state/hosts";
import { names, toast, toastFailed } from "../../app/toast";
import { movesHost, useMoves, waitingMove } from "../../state/moves";
import type { CopyMove } from "./clipboard";
import { Modal } from "./common";
import { CopyConfirm, confirmTitle } from "./CopyConfirm";
import type { CopyMoveDone } from "./CopyMoveResult";
import { n } from "./copyMoveText";
import { DestinationPicker } from "./DestinationPicker";
import type { ExtraFolder } from "./FolderTree";
import { within } from "./moves";
import { formOf, targetOf, useCopyPreview, type Dest } from "./useCopyPreview";

/** Core's refusal, by kind, when who can open them changed after the confirm was shown (review F3, R1-3). */
const READERS_CHANGED = "ReadersChanged";

/** Review R1-5: "Already moving to ARIA: gpu-1, gpu-2." when some of these wait to be removed by another move. */
function already(moves: readonly PendingMoveDto[], hosts: readonly HostSummary[], req: CopyMove): string | null {
  const parts = moves.filter(waitingMove).flatMap((m) => {
    const ls = hosts
      .filter(
        (h) =>
          movesHost(m, h, req.from) && (req.hosts.includes(h.id) || req.folders.some((f) => within(h.folder, [...f]))),
      )
      .map((h) => h.label);
    return ls.length ? [`${m.to_name}: ${ls.join(", ")}`] : [];
  });
  return parts.length ? `Already moving to ${parts.join("; ")}.` : null;
}

/**
 * Copy to… / Move to… between vaults (owner R3, board OwnerCopyMove): pick a destination (B), then the confirm (C).
 * Nothing is written until the confirm's button; a refusal (E) keeps the dialog open. `req.dest` (a Paste in another
 * vault) opens the confirm at once. A destination in the source vault itself goes back through the tab's own paste
 * (`onSameVault`).
 */
export function CopyMoveDialog({
  req,
  extra,
  onClose,
  onDone,
  onSameVault,
}: {
  req: CopyMove;
  /** Folders that exist only in the Hosts tab: destinations too. */
  extra: readonly ExtraFolder[];
  onClose: () => void;
  onDone: (d: CopyMoveDone) => void;
  onSameVault: (mode: CopyMove["mode"], path: readonly string[]) => void;
}) {
  const vaults = useHosts((s) => s.vaults);
  const hosts = useHosts((s) => s.hosts);
  const [mode, setMode] = useState(req.mode);
  const [dest, setDest] = useState<Dest | null>(req.dest ?? null);
  const [newName, setNewName] = useState<string | null>(null);
  const [run, setRun] = useState<{ busy: boolean; err?: string }>({ busy: false });
  const p = useCopyPreview(req, dest, newName, mode);
  const moves = useMoves((s) => s.moves);
  const name = (id: string) => vaults.find((v) => v.id === id)?.name ?? "the vault";
  const nothing = mode === "move" ? "Nothing was moved." : "Nothing was copied.";

  async function commit() {
    if (!dest || !p.dto) return;
    setRun({ busy: true });
    // What was picked, by name: folders by their last segment, hosts by label.
    const items = names([
      ...req.folders.map((f) => f[f.length - 1] ?? ""),
      ...req.hosts.map((id) => hosts.find((h) => h.id === id)?.label ?? id),
    ]);
    const [done, verb] = mode === "move" ? ["Moved", "move"] : ["Copied", "copy"];
    try {
      const out = await commands.copyToVault(formOf(req, dest, newName, p.also, p.dto.readers_digest), mode);
      toast(`${done} ${items} to ${name(dest.vault)}`);
      onDone({ mode, to: dest.vault, from: name(req.from), dto: out, along: p.along });
    } catch (e) {
      // Who can open them changed since this was shown: ask again, so the names are the ones sealed to. Not a failure.
      if (isAppError(e) && e.kind === READERS_CHANGED) {
        p.again();
        return setRun({ busy: false, err: errText(e) });
      }
      // Otherwise core's own words: a failed change leaves nothing, or says what it could not undo.
      setRun({ busy: false, err: toastFailed(`Couldn't ${verb} ${items}`, e) });
    }
  }

  if (p.opening) return null;
  if (p.dto && dest) {
    const place = [name(dest.vault), ...targetOf(dest, newName)].join(" › ");
    return (
      <Modal title={confirmTitle(mode, p.dto, p.along, place)} onClose={onClose}>
        <CopyConfirm
          mode={mode}
          dto={p.dto}
          source={name(req.from)}
          already={already(moves, hosts, req)}
          jumps={p.jumps}
          along={p.along}
          err={run.err ?? null}
          busy={run.busy || p.pending}
          onToggle={p.toggle}
          onCancel={onClose}
          onGo={() => void commit()}
        />
      </Modal>
    );
  }

  const teams = teamIds(vaults);
  const what =
    req.folders.length + req.hosts.length > 1
      ? n(req.folders.length + req.hosts.length, "item")
      : (req.folders[0]?.[req.folders[0].length - 1] ?? hosts.find((h) => h.id === req.hosts[0])?.label ?? "item");
  const inSrc = (h: { vault_id: string }) => (teams.has(req.from) ? h.vault_id === req.from : !teams.has(h.vault_id));
  const count = hosts.filter(
    (h) => req.hosts.includes(h.id) || (inSrc(h) && req.folders.some((g) => within(h.folder, [...g]))),
  ).length;
  const go = () => {
    if (!dest) return;
    if (dest.vault !== req.from) return p.start();
    onSameVault(mode, targetOf(dest, newName));
    onClose();
  };
  return (
    <Modal title={`Copy or move ${what}`} onClose={onClose} wide>
      {p.err && (
        <p role="alert" className="err cm-refused">
          {`${p.err} ${nothing}`}
        </p>
      )}
      <p className="dim">{n(count, "host")}, with the identities, keys and host keys they use.</p>
      <DestinationPicker
        req={req}
        extra={extra}
        mode={mode}
        dest={dest}
        newName={newName}
        onMode={(m) => {
          setMode(m);
          p.reset();
        }}
        onDest={(d) => {
          setDest(d);
          p.reset();
        }}
        onNewName={(v) => {
          setNewName(v);
          p.reset();
        }}
      />
      <div className="dlg-actions">
        <button type="button" className="btn" onClick={onClose}>
          Cancel
        </button>
        <button type="button" className="btn btn-primary" disabled={!dest || p.pending} onClick={go}>
          {mode === "move" ? "Move…" : "Copy…"}
        </button>
      </div>
    </Modal>
  );
}
