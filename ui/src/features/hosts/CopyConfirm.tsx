import type { CopyToVaultDto } from "../../bindings";
import type { CopyMove } from "./clipboard";
import { confirmRows, encryptedLine, whatGoes, type Along } from "./copyMoveText";

/**
 * C: what goes, what is copied instead and why, and who it is encrypted for (names from the team's verified policy only,
 * per folder when they differ). It says when the change waits in the Sync center, and, for a move into a team vault, that
 * the originals stay until it is sent. A move never opens R2's first-secret confirm: this one already says it.
 */
export function CopyConfirm({
  mode,
  dto,
  source,
  already,
  jumps,
  along,
  err,
  busy,
  onToggle,
  onCancel,
  onGo,
}: {
  mode: CopyMove["mode"];
  dto: CopyToVaultDto;
  source: string;
  /** Some of these already wait to be removed by another move (review R1-5): said first. */
  already: string | null;
  jumps: readonly Along[];
  along: readonly Along[];
  err: string | null;
  busy: boolean;
  onToggle: (id: string, on: boolean) => void;
  onCancel: () => void;
  onGo: () => void;
}) {
  const encrypted = dto.secrets > 0 ? encryptedLine(dto.encrypted_for) : null;
  return (
    <>
      {err && (
        <p role="alert" className="err cm-refused">
          {err}
        </p>
      )}
      {already && (
        <p className="cm-refused">
          {already} Their originals go once that copy has gone out; this makes another copy of them.
        </p>
      )}
      {encrypted && <p>{encrypted}</p>}
      <ul className="cm-items" aria-label="What goes">
        {confirmRows(mode, dto, along).map((r) => (
          <li key={r.name}>
            <span>{r.name}</span>
            <span className="dim">{r.what}</span>
          </li>
        ))}
      </ul>
      {jumps.map((j) => (
        <label key={j.id} className="cm-also">
          <input
            type="checkbox"
            checked={along.some((a) => a.id === j.id)}
            onChange={(e) => onToggle(j.id, e.currentTarget.checked)}
          />
          <span>
            Also copy {j.label}
            <span className="dim small cm-sub">
              Jump host outside the selection; left out, the copies dial directly.
            </span>
          </span>
        </label>
      ))}
      {dto.deferred && <p className="dim small">The originals stay in {source} until the copy has gone out.</p>}
      {dto.waits && <p className="dim small">They wait in the Sync center until you send them.</p>}
      <div className="dlg-actions">
        <button type="button" className="btn" onClick={onCancel}>
          Cancel
        </button>
        <button type="button" className="btn btn-primary" disabled={busy} onClick={onGo}>
          {mode === "move" ? "Move" : "Copy"}
        </button>
      </div>
    </>
  );
}

/** The confirm's title: "Move 4 hosts, copy bastion-eu to ARIA Team Vault › prod?". */
export const confirmTitle = (mode: CopyMove["mode"], dto: CopyToVaultDto, along: readonly Along[], place: string) =>
  `${whatGoes(mode, dto, along)} to ${place}?`;
