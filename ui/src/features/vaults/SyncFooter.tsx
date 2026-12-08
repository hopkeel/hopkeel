import { useEffect, useState, type KeyboardEvent } from "react";
import type { VaultSummaryDto } from "../../bindings";
import { ItemMenu, isMenuKey, useItemMenu } from "../../app/ItemMenu";
import { Icon } from "../../app/icons";
import { useHosts } from "../../state/hosts";
import { requestEditor } from "../../state/ui";
import { Confirm } from "../hosts/common";
import { andList } from "../settings/DeviceDialogs";
import { dropConflicts, loadConflicts, openResolve, useConflicts } from "./conflicts/store";
import { Dot } from "./Dot";
import { openSyncCenter } from "./center/store";
import { openVault } from "./store";
import { SyncPopover } from "./SyncPopover";
import { discardLocal, pushMine, runSyncNow, seenCameIn, useNow, useSync } from "./sync";
import { footerRow, type LoudButton } from "./syncRow";
import { rowMenuItems } from "./vaultActions";
import { useOpenVaultId } from "./VaultMenu";
import { UnfinishedMoves } from "./UnfinishedMoves";

const changes = (n: number) => `${n} ${n === 1 ? "change" : "changes"}`;

/** The quiet lines above the open vault's sync row: what waits to be sent, and what came in (owner R2 E, F). Counts
 * only because each drives its action. */
function FooterNotes({ v }: Readonly<{ v: VaultSummaryDto }>) {
  const came = useSync((s) => s.cameIn[v.id] ?? 0);
  return (
    <>
      {/* Board UsabilityTokenFollows 3: synced from the personal vault, on every device until the token is replaced. */}
      {v.token_readable_by && v.token_readable_by.length > 0 && (
        <p className="v-fnote" role="status">
          <span>Replace the access token: {andList(v.token_readable_by)} could open it.</span>
        </p>
      )}
      {v.ready_to_send > 0 && (
        <p className="v-fnote" role="status">
          <span>{v.ready_to_send} ready to send</span>
          <button
            type="button"
            className="link-btn"
            aria-label={`Review ${changes(v.ready_to_send)} ready to send in ${v.name}`}
            onClick={() => openSyncCenter(v.id)}
          >
            Review
          </button>
        </p>
      )}
      {came > 0 && (
        <p className="v-fnote" role="status">
          <span>{changes(came)} came in</span>
          <button
            type="button"
            className="link-btn"
            aria-label={`View ${changes(came)} that came in to ${v.name}`}
            onClick={() => {
              seenCameIn(v.id);
              openVault(v.id, "activity");
            }}
          >
            View
          </button>
        </p>
      )}
    </>
  );
}

/** The Hosts nav footer (M3SyncStatus, owner R2 B): the open vault's sync state, quiet unless something needs the
 * person; the other vaults' states are in the vault menu. A click opens the row's popover, a right-click its menu. */
export function SyncFooter() {
  const vaults = useHosts((s) => s.vaults);
  const openId = useOpenVaultId();
  const running = useSync((s) => s.running);
  const lastAt = useSync((s) => s.lastAt);
  const menu = useItemMenu();
  const [pop, setPop] = useState<{ id: string; el: HTMLElement } | null>(null);
  const [ask, setAsk] = useState<{
    id: string;
    kind: "push" | "discard";
  } | null>(null);
  const now = useNow();
  const status = useConflicts((s) => s.status);
  // Host rows show a conflict icon from this list; it follows each vault's conflict count.
  useEffect(() => {
    for (const v of vaults) {
      if (v.conflicts > 0) void loadConflicts(v.id);
      else dropConflicts(v.id);
    }
  }, [vaults]);
  if (vaults.length === 0) return null;
  const shown = vaults.find((v) => v.id === openId);
  const target = vaults.find((v) => v.id === pop?.id);
  const asked = vaults.find((v) => v.id === ask?.id);
  const menuVault = vaults.find((v) => v.id === menu.openFor);
  const press = (v: VaultSummaryDto, b: LoudButton["id"], el: HTMLElement) => {
    // A team vault has no Changes section (owner 2026-11-23): its review and refusals are the Sync center's.
    if (b === "review" && v.role === "owner") openVault(v.id, "changes");
    else if (b === "review" || b === "refused") openSyncCenter(v.id);
    else if (b === "resolve") void openResolve(v.id);
    else if (b === "signin") void runSyncNow(v.id);
    else if (b === "discard") setAsk({ id: v.id, kind: "discard" });
    else if (b === "token") openVault(v.id, "settings");
    else if (b === "backup") requestEditor({ kind: "remote" });
    else setPop({ id: v.id, el });
  };
  return (
    <div className="v-foot" role="group" aria-label="Sync">
      {shown && <FooterNotes v={shown} />}
      <UnfinishedMoves />
      {vaults
        .filter((v) => v.id === openId)
        .map((v) => {
          const row = footerRow(v, {
            now,
            running: !!running[v.id],
            ...(lastAt[v.id] ? { lastAt: lastAt[v.id] } : {}),
          });
          if (row.kind === "loud")
            return (
              <div key={v.id} className="v-loud" data-tone={row.tone} role="status">
                <span className="v-srn">{v.name}</span>
                <span className="v-ls">
                  {row.tone === "danger" ? <Dot dot="fail" /> : <Icon name="alert" size={14} />}
                  <span>{row.title}</span>
                </span>
                <span className="v-ld">{row.detail}</span>
                <span className="v-lbs">
                  {row.buttons.map((b) => (
                    <button
                      key={b.id}
                      type="button"
                      className="btn v-lb"
                      aria-label={
                        b.id === "review"
                          ? `Review ${row.title} in ${v.name}`
                          : b.id === "resolve"
                            ? `Resolve the conflict in ${row.detail.split(" wait")[0]}`
                            : undefined
                      }
                      onClick={(e) =>
                        press(v, b.id, e.currentTarget.closest<HTMLElement>(".v-loud") ?? e.currentTarget)
                      }
                    >
                      {b.label}
                    </button>
                  ))}
                </span>
              </div>
            );
          const text = `${row.label}${row.detail ? `, ${row.detail}` : ""}`;
          return (
            <button
              key={v.id}
              type="button"
              className="v-sr"
              aria-label={`${v.name} sync: ${text}`}
              aria-haspopup="dialog"
              onClick={(e) => setPop({ id: v.id, el: e.currentTarget })}
              onContextMenu={menu.onContextMenu(v.id)}
              onKeyDown={(e: KeyboardEvent) => isMenuKey(e) && menu.onKey(v.id, e)}
            >
              <span className="v-srn">{v.name}</span>
              <span className="v-srs">
                <Dot dot={row.dot} />
                <span className="v-srt">{row.label}</span>
                {row.detail && <span className="v-srd">· {row.detail}</span>}
              </span>
            </button>
          );
        })}
      {/* Always mounted, so a resolve's outcome is announced (A-05). */}
      <p role="status" className="sr" data-testid="resolve-status">
        {status}
      </p>
      {target && pop && (
        <SyncPopover
          vault={target}
          anchor={pop.el}
          onClose={() => setPop(null)}
          onAsk={(kind) => setAsk({ id: target.id, kind })}
        />
      )}
      <ItemMenu
        m={menu}
        id={menu.openFor ?? ""}
        items={menuVault ? rowMenuItems(menuVault) : []}
        menuLabel={`Sync actions for ${menuVault?.name ?? ""}`}
      />
      {asked && ask?.kind === "push" && (
        <Confirm
          title="Replace the repository's history with your version?"
          body="Hopkeel sends the version this device trusts and overwrites what is on the server now. Anything only on the server is lost from it (it may still exist in other members' copies)."
          action="Send my version"
          typed={asked.name}
          onClose={() => setAsk(null)}
          onConfirm={() => pushMine(asked.id)}
        />
      )}
      {asked && ask?.kind === "discard" && asked.state.type === "LocalChangesRefused" && asked.state.count > 0 && (
        <Confirm
          title={`Discard ${asked.state.count} ${asked.state.count === 1 ? "change" : "changes"} on this computer?`}
          body="They're removed from your vault and kept in a recovery copy on this computer."
          action="Discard"
          typed={asked.name}
          onClose={() => setAsk(null)}
          onConfirm={() => discardLocal(asked.id)}
        />
      )}
    </div>
  );
}
