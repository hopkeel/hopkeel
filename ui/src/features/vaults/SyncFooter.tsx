import { useState, type KeyboardEvent } from "react";
import type { VaultSummaryDto } from "../../bindings";
import { ItemMenu, isMenuKey, useItemMenu } from "../../app/ItemMenu";
import { Icon } from "../../app/icons";
import { useHosts } from "../../state/hosts";
import { Confirm } from "../hosts/common";
import { Dot } from "./Dot";
import { openVault } from "./store";
import { SyncPopover } from "./SyncPopover";
import { discardLocal, pushMine, runSyncNow, useNow, useSync } from "./sync";
import { footerRow, type LoudButton } from "./syncRow";
import { rowMenuItems } from "./vaultActions";

/** The Hosts nav footer (M3SyncStatus): one row per vault, quiet unless something needs the person. A click opens the
 * row's popover, a right-click its menu. */
export function SyncFooter() {
  const vaults = useHosts((s) => s.vaults);
  const running = useSync((s) => s.running);
  const lastAt = useSync((s) => s.lastAt);
  const menu = useItemMenu();
  const [pop, setPop] = useState<{ id: string; el: HTMLElement } | null>(null);
  const [ask, setAsk] = useState<{
    id: string;
    kind: "push" | "discard";
  } | null>(null);
  const now = useNow();
  if (vaults.length === 0) return null;
  const target = vaults.find((v) => v.id === pop?.id);
  const asked = vaults.find((v) => v.id === ask?.id);
  const menuVault = vaults.find((v) => v.id === menu.openFor);
  const press = (v: VaultSummaryDto, b: LoudButton["id"], el: HTMLElement) => {
    if (b === "review" || b === "resolve") openVault(v.id, "changes");
    else if (b === "signin") void runSyncNow(v.id);
    else if (b === "discard") setAsk({ id: v.id, kind: "discard" });
    else setPop({ id: v.id, el });
  };
  return (
    <div className="v-foot" role="group" aria-label="Sync">
      {vaults.map((v) => {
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
                    onClick={(e) => press(v, b.id, e.currentTarget.closest<HTMLElement>(".v-loud") ?? e.currentTarget)}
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
          title="Replace the remote's history with your version?"
          body="Hopkeel pushes the version this device trusts and overwrites what is on the server now. Anything only on the server is lost from it (it may still exist in other members' copies)."
          action="Push my version"
          onClose={() => setAsk(null)}
          onConfirm={() => pushMine(asked.id)}
        />
      )}
      {asked && ask?.kind === "discard" && asked.state.type === "LocalChangesRefused" && asked.state.count > 0 && (
        <Confirm
          title={`Discard ${asked.state.count} ${asked.state.count === 1 ? "change" : "changes"} on this computer?`}
          body="They're removed from your vault and kept in a recovery copy on this computer."
          action="Discard"
          onClose={() => setAsk(null)}
          onConfirm={() => discardLocal(asked.id)}
        />
      )}
    </div>
  );
}
