import { useState } from "react";
import type { DeviceVaultDto } from "../../bindings";
import { Icon } from "../../app/icons";
import { secretsText } from "../vaults/members/reencrypt";

/** A failed row's retry: its label, and the work (the caller puts the new row in place). */
export type Retry = { label: (r: DeviceVaultDto) => string; run: (r: DeviceVaultDto) => Promise<void> };

function RetryButton({ row, retry }: Readonly<{ row: DeviceVaultDto; retry: Retry }>) {
  const [busy, setBusy] = useState(false);
  return (
    <button
      type="button"
      className="link-btn"
      disabled={busy}
      onClick={() => {
        setBusy(true);
        void retry.run(row).finally(() => setBusy(false));
      }}
    >
      {retry.label(row)}
    </button>
  );
}

/** What a device change did in each vault (Approve, Rename, Revoke, Regenerate): a row per vault, a mark and words
 * (A-07), and for a failed row the caller's retry. */
export function VaultRows({ rows, retry }: Readonly<{ rows: readonly DeviceVaultDto[]; retry?: Retry }>) {
  if (rows.length === 0) return null;
  return (
    <ul className="dv-rows" aria-label="Vaults">
      {rows.map((r) => (
        <li key={r.vault_id} data-ok={r.error ? undefined : ""}>
          <Icon name={r.error ? "alert" : "check"} />
          <span className="dv-rn">{r.name || "Unnamed vault"}</span>
          <span className="dv-rd dim small">
            {r.error
              ? r.error
              : [
                  r.secrets > 0 ? `${secretsText(r.secrets)} re-encrypted` : "Done",
                  r.waiting > 0 ? `${secretsText(r.waiting)} wait for an admin or editor to re-encrypt` : null,
                ]
                  .filter(Boolean)
                  .join(" · ")}
          </span>
          {r.error && retry && <RetryButton row={r} retry={retry} />}
        </li>
      ))}
    </ul>
  );
}
