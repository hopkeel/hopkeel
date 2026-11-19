import type { ReactNode } from "react";
import { hasTab, useSessions } from "../state/sessions";
import { toggleRail, useUi } from "../state/ui";
import { AttentionPill } from "../features/files/Attention";
import { togglePane, usePaneOpen, useSideCtx } from "../features/sidepane/useSidePane";
import { IS_MAC } from "./platform";
import { WindowButtons } from "./WindowButtons";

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
        <svg width="13" height="13" viewBox="0 0 13 13" aria-hidden="true">
          <circle cx="5.5" cy="5.5" r="4" fill="none" stroke="currentColor" strokeWidth="1.4" />
          <path d="M8.6 8.6 12 12" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
        </svg>
        Search or connect
        <kbd>{IS_MAC ? "⌘K" : "Ctrl+K"}</kbd>
      </button>
      {isSession && <AttentionPill ctx={ctx} />}
      <button
        className="bar-btn"
        aria-label="Views"
        aria-pressed={viewsOpen}
        title="Views (side pane)"
        disabled={!isSession}
        onClick={() => togglePane(ctx)}
      >
        <svg width="16" height="14" viewBox="0 0 16 14" fill="none" stroke="currentColor" aria-hidden="true">
          <rect x="1" y="1.5" width="14" height="11" rx="1.5" strokeWidth="1.3" />
          <path d="M8 1.5v11" strokeWidth="1.3" />
        </svg>
      </button>
      <button
        className="bar-btn"
        aria-label="Rail"
        aria-pressed={railOpen}
        title="Rail (⌘I / Ctrl+Alt+I)"
        onClick={toggleRail}
      >
        <svg width="16" height="14" viewBox="0 0 16 14" fill="none" stroke="currentColor" aria-hidden="true">
          <rect x="1" y="1.5" width="14" height="11" rx="1.5" strokeWidth="1.3" />
          <path d="M11 1.5v11" strokeWidth="1.3" />
        </svg>
      </button>
    </>
  );
}
