import { useEffect, useRef, type KeyboardEvent } from "react";
import { useHosts } from "../../../state/hosts";
import { useSettings } from "../../../state/tabs";
import { useUi } from "../../../state/ui";
import { OPEN_DIALOG } from "../../prompts/dialog";
import { PERSONAL_COLOUR, vaultInk } from "../colours";
import { AllVaults } from "./AllVaults";
import { SYNC_TAB, leaveSyncCenter, useSyncCenter } from "./store";
import { VaultView } from "./VaultView";
import { needs, problemOf } from "./words";
import "./center.css";

/** An open menu or dialog keeps its own Escape. */
const OVERLAY = `${OPEN_DIALOG}, [role="menu"][data-open]`;

/** The Sync center (owner 2026-11-23, board M3SyncCenter): a full page like Settings. Left, All vaults and each open
 * vault (a dot when it needs you, never a count); right, the view. Escape goes back to the tab it was opened from. */
export function SyncCenter() {
  const view = useSyncCenter((s) => s.view);
  const vaults = useHosts((s) => s.vaults);
  const colours = useSettings((s) => s.vaultColours);
  const shown = useUi((s) => s.active === SYNC_TAB);
  const heading = useRef<HTMLHeadingElement>(null);
  const vault = vaults.find((v) => v.id === view);
  // Focus lands on the page heading whenever the page or its view comes up (A-06).
  useEffect(() => {
    if (shown) heading.current?.focus();
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- the view is the trigger: a new view's heading takes focus
  }, [shown, view]);
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || e.defaultPrevented || document.querySelector(OVERLAY)) return;
    e.preventDefault();
    leaveSyncCenter();
  };
  const go = (id: string) => useSyncCenter.setState({ view: id });
  return (
    // oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- Escape from anywhere on the page goes back; every control in it is a native one
    <div className="sc" onKeyDown={onKey}>
      <nav className="sc-nav" aria-label="Sync center">
        <div className="sc-nt">Sync center</div>
        <button type="button" className="sc-ni" aria-current={!vault ? "page" : undefined} onClick={() => go("all")}>
          All vaults
        </button>
        <div className="sc-nh" aria-hidden="true">
          Vaults
        </div>
        {vaults.map((v) => {
          const attn = needs(v) > 0 || problemOf(v) !== null;
          return (
            <button
              key={v.id}
              type="button"
              className="sc-ni"
              aria-current={vault?.id === v.id ? "page" : undefined}
              aria-label={attn ? `${v.name}, needs you` : v.name}
              onClick={() => go(v.id)}
            >
              <span className="vdot" style={vaultInk(colours[v.id] ?? PERSONAL_COLOUR)} aria-hidden="true" />
              <span className="sc-nn">{v.name}</span>
              {attn && <span className="sc-nd" aria-hidden="true" />}
            </button>
          );
        })}
      </nav>
      <section className="sc-body" aria-label={vault ? `${vault.name} sync` : "All vaults"}>
        {vault ? <VaultView key={vault.id} v={vault} heading={heading} /> : <AllVaults heading={heading} />}
      </section>
    </div>
  );
}
