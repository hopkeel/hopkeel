import { Popover } from "@base-ui/react/popover";
import type { VaultSummaryDto } from "../../bindings";
import { Dot } from "./Dot";
import { serverName } from "./serverName";
import { footerRow } from "./syncRow";
import { runSyncNow, setPaused, useNow, useSync } from "./sync";
import { canSync, openSyncSettings } from "./vaultActions";

const WHY: Partial<Record<string, string>> = {
  UpToDate: "Everything on this computer is synced.",
  Offline: "Can't reach the repository. Edits wait on this computer and sync when it's back.",
  Behind: "Fetched and verified; the incoming changes apply on the next sync.",
  PushFailed: "Hopkeel gets and checks the new changes, then sends again on its own.",
  Paused: "Sync paused. Your edits wait on this computer.",
  LocalOnly: "This vault has no repository; it lives on this computer.",
  NotSynced: "Not synced since you unlocked.",
  HistoryRewritten:
    "Someone replaced the vault's history on {server}. Hopkeel keeps using the version you trust and won't send. Ask an admin to check {server}.",
  LocalChangesRefused: "The vault no longer accepts these changes. Discard them to continue.",
  WaitingForReview: "Unverified changes wait for your review.",
  Conflicts: "Resolve the conflicts to finish syncing.",
};

/** The popover a footer row opens (M3SyncStatus, M3SyncStates): what the state means, the remote, and its actions. */
export function SyncPopover({
  vault: v,
  anchor,
  onClose,
  onAsk,
}: Readonly<{
  vault: VaultSummaryDto;
  anchor: HTMLElement;
  onClose: () => void;
  onAsk: (kind: "push" | "discard") => void;
}>) {
  const lastAt = useSync((s) => s.lastAt[v.id]);
  const running = useSync((s) => !!s.running[v.id]);
  const now = useNow();
  const fail = useSync((s) => s.fail[v.id]);
  const row = footerRow(v, {
    running,
    now,
    ...(lastAt ? { lastAt } : {}),
  });
  const title = row.kind === "loud" ? row.title : row.label;
  const paused = v.state.type === "Paused";
  // A rewritten history stops everything but the admin's decision (M3SyncStates 2a).
  const rewritten = v.state.type === "HistoryRewritten";
  const act = (f: () => void) => () => (onClose(), f());
  const why =
    v.attention?.type === "Error"
      ? v.attention.message
      : v.attention
        ? "Hopkeel needs your answer to reach the repository. Sync now asks."
        : v.state.type === "PushFailed"
          ? `${v.state.reason}. ${v.state.kind === "Ahead" ? (WHY.PushFailed ?? "") : "Your changes stay here until the server takes them."}`
          : WHY[v.state.type]?.split("{server}").join(serverName(v.remote));
  const time = lastAt
    ? new Date(lastAt * 1000).toLocaleTimeString([], {
        hour: "2-digit",
        minute: "2-digit",
      })
    : null;
  return (
    <Popover.Root open onOpenChange={(o) => o || onClose()}>
      <Popover.Portal>
        <Popover.Positioner anchor={anchor} side="right" align="end" sideOffset={8} collisionPadding={8}>
          <Popover.Popup className="v-pop" aria-label={`${v.name} sync`} finalFocus={() => anchor}>
            <div className="v-pop-h">
              {row.kind === "quiet" && <Dot dot={row.dot} />}
              <b>{title}</b>
              {time && <span className="dim">· {time}</span>}
            </div>
            {why && <span className="v-pop-t">{why}</span>}
            {fail && (
              <span role="alert" className="err small">
                {fail}
              </span>
            )}
            {v.remote && <span className="v-fp v-pop-u">{v.remote}</span>}
            <div className="v-pop-a">
              {paused && (
                <button type="button" className="btn btn-primary" onClick={act(() => void setPaused(v.id, false))}>
                  Resume sync
                </button>
              )}
              {v.state.type === "HistoryRewritten" && v.role !== "member" && (
                <button type="button" className="btn btn-danger" onClick={act(() => onAsk("push"))}>
                  Send my version…
                </button>
              )}
              {canSync(v) && !rewritten && (
                <button type="button" className="btn" disabled={running} onClick={act(() => void runSyncNow(v.id))}>
                  Sync now
                </button>
              )}
              {v.state.type === "LocalChangesRefused" && (
                <button type="button" className="btn btn-danger" onClick={act(() => onAsk("discard"))}>
                  Discard…
                </button>
              )}
              {!rewritten && (
                <button type="button" className="btn" onClick={act(openSyncSettings)}>
                  Sync settings…
                </button>
              )}
              {v.remote && !paused && !rewritten && (
                <button type="button" className="btn" onClick={act(() => void setPaused(v.id, true))}>
                  Pause sync
                </button>
              )}
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
