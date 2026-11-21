import type { ReactNode } from "react";
import { hasTab, useSessions } from "../state/sessions";
import { toggleRail, useRailShown, useUi } from "../state/ui";
import { Bell } from "../features/notify/Bell";
import { togglePane, usePaneOpen, useSideCtx } from "../features/sidepane/useSidePane";
import { IS_MAC } from "./platform";
import { WindowButtons } from "./WindowButtons";
import { Icon, IconButton } from "./icons";

/**
 * The window's own frame: mark, `children` (the tabs), `right` (search, bell, views, rail), then the window buttons.
 * A bare data-tauri-drag-region only drags on direct hits, so empty areas carry it and controls stay clickable.
 */
export function TitleBar({ children, right }: { children?: ReactNode; right?: ReactNode }) {
  return (
    <header className="titlebar" data-tauri-drag-region data-mac={IS_MAC || undefined}>
      <span className="mark" data-tauri-drag-region="deep">
        <svg width="18" height="18" viewBox="0 0 20 20" role="img" aria-label="Hopkeel">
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

/** Right side of the bar: the palette pill, the notification bell, and the views and rail toggles. */
export function BarActions({ onOpenPalette }: { onOpenPalette?: () => void }) {
  const railOpen = useRailShown();
  const editorOpen = useUi((s) => s.editor !== null);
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
      <Bell />
      <IconButton
        icon="panelSplit"
        label="Views"
        shortcut="side pane"
        bar
        className="bar-btn"
        aria-pressed={viewsOpen}
        disabled={!isSession}
        onClick={() => togglePane(ctx)}
      />
      <IconButton
        icon="panelRight"
        label="Rail"
        // The flyover hides the rail; the tooltip says why the toggle is off.
        shortcut={editorOpen ? "Close the editor to show the rail" : "⌘I / Ctrl+Alt+I"}
        bar
        className="bar-btn"
        aria-pressed={railOpen}
        disabled={editorOpen}
        onClick={toggleRail}
      />
    </>
  );
}
