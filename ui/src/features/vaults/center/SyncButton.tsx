import { Icon } from "../../../app/icons";
import { useHosts } from "../../../state/hosts";
import { useUi } from "../../../state/ui";
import { SYNC_TAB, openSyncCenter } from "./store";
import { needs } from "./words";

/** Title bar, beside the bell, in every tab: opens the Sync center. Its badge counts the changes that need the person
 * (to send and to review, across vaults): the number drives the action. */
export function SyncButton() {
  const n = useHosts((s) => s.vaults.reduce((sum, v) => sum + needs(v), 0));
  const on = useUi((s) => s.active === SYNC_TAB);
  return (
    <button
      type="button"
      className="bar-btn sc-btn"
      data-on={on || undefined}
      aria-label={`Sync center, ${n ? `${n} ${n === 1 ? "change needs" : "changes need"} you` : "nothing needs you"}`}
      title="Sync center"
      onClick={() => openSyncCenter()}
    >
      <Icon name="sync" size={16} />
      {n > 0 && (
        <span className="bell-badge" aria-hidden="true">
          {n}
        </span>
      )}
    </button>
  );
}
