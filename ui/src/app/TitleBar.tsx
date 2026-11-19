import type { ReactNode } from "react";
import { hasTab, useSessions } from "../state/sessions";
import { toggleRail, useUi } from "../state/ui";
import { AttentionPill } from "../features/files/Attention";
import { togglePane, usePaneOpen, useSideCtx } from "../features/sidepane/useSidePane";
import { IS_MAC } from "./platform";
import { WindowButtons } from "./WindowButtons";
import { Icon } from "./icons";

/**
 * The window's own frame: mark, `children` (the tabs), `right` (pill, rail), then the window buttons.
 * A bare data-tauri-drag-region only drags on direct hits, so empty areas carry it and controls stay clickable.
 */
export function TitleBar({ children, right }: { children?: ReactNode; right?: ReactNode }) {
  return (
    <header className="titlebar" data-tauri-drag-region data-mac={IS_MAC || undefined}>
      <span className="mark" data-tauri-drag-region="deep">
        <svg width="18" height="18" viewBox="0 0 20 20" role="img" aria-label="Hopline">
          <path d="M3 15 L10 9 L17 5" fill="none" stroke="var(--accent)" strokeWidth="1.6" strokeLinecap="round" />
          <circle cx="3" cy="15" r="2.3" fill="var(--accent)" />
          <circle cx="10" cy="9" r="2.3" fill="var(--bar)" stroke="var(--accent)" strokeWidth="1.6" />
          <circle cx="17" cy="5" r="2.3" fill="var(--accent)" />
        </svg>
      </span>
      {children}
      <span className="bar-fill" data-tauri-drag-region />
      {right && (
        <div className="bar-actions" data-tauri-drag-region>
          {right}
        </div>
      )}
      {!IS_MAC && <WindowButtons />}
    </header>
  );
}

/** Right side of the bar: the palette pill and the rail toggle. */
export function BarActions({ onOpenPalette }: { onOpenPalette?: () => void }) {
  const railOpen = useUi((s) => s.railOpen);
  const active = useUi((s) => s.active);
  const isSession = useSessions((s) => hasTab(s.sessions, active));
  const viewsOpen = usePaneOpen(active);
  const ctx = useSideCtx(active);
  return (
    <>
      <button
        className="cmd-pill"
        aria-label="Search or connect"
        aria-keyshortcuts={IS_MAC ? "Meta+K" : "Control+K"}
        onClick={onOpenPalette}
      >
        <Icon name="search" />
        Search or connect
        <kbd>{IS_MAC ? "⌘K" : "Ctrl+K"}</kbd>
      </button>
      {isSession && <AttentionPill ctx={ctx} />}
      {/* A-08 rule 4: the side pane and rail toggles have no icon in the table, so they are text. */}
      <button
        className="bar-btn bar-text"
        aria-pressed={viewsOpen}
        title="Views (side pane)"
        disabled={!isSession}
        onClick={() => togglePane(ctx)}
      >
        Views
      </button>
      <button className="bar-btn bar-text" aria-pressed={railOpen} title="Rail (⌘I / Ctrl+Alt+I)" onClick={toggleRail}>
        Rail
      </button>
    </>
  );
}
