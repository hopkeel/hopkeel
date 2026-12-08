import type { CSSProperties, ReactNode } from "react";
import { hasTab, useSessions } from "../state/sessions";
import { toggleRail, useRailShown, useUi } from "../state/ui";
import { RAIL_NOTE, SIDE_NOTE, useInShownView } from "../features/split/split";
import { Bell } from "../features/notify/Bell";
import { SyncButton } from "../features/vaults/center/SyncButton";
import { togglePane, usePaneOpen, useSideCtx } from "../features/sidepane/useSidePane";
import { IS_MAC } from "./platform";
import { WindowButtons } from "./WindowButtons";
import { Icon, IconButton } from "./icons";
import { keyOf } from "./shortcuts";

/**
 * The window's own frame: mark, `children` (the tabs), `right` (search, bell, views, rail), then the window buttons.
 * A bare data-tauri-drag-region only drags on direct hits, so empty areas carry it and controls stay clickable.
 */
export function TitleBar({
  children,
  right,
  lead,
}: {
  children?: ReactNode;
  right?: ReactNode;
  /** Tabs on the left: the bar's width; the mark sits in its icon column and the search centres over the rest. */
  lead?: number;
}) {
  return (
    <header
      className="titlebar"
      data-tauri-drag-region
      data-mac={IS_MAC || undefined}
      data-lead={lead !== undefined || undefined}
      style={lead !== undefined ? ({ "--lead": `${lead}px` } as CSSProperties) : undefined}
    >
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

/** The palette pill: "Search or connect" with its key. */
export function SearchPill({ onOpenPalette }: { onOpenPalette?: () => void }) {
  return (
    <button
      className="cmd-pill"
      data-tour="palette"
      aria-label="Search or connect"
      aria-keyshortcuts={IS_MAC ? "Meta+K" : "Control+K"}
      onClick={onOpenPalette}
    >
      <Icon name="search" />
      <span>
        Search<span className="pill-more"> or connect</span>
      </span>
      <kbd>{IS_MAC ? "⌘K" : "Ctrl+K"}</kbd>
    </button>
  );
}

/** Right side of the bar: the palette pill (tabs on top; on the left it is centred, outside), the Sync center button,
 * the notification bell, Settings (F5: always in sight), and the views and rail toggles. */
export function BarActions({ onOpenPalette, pill = true }: { onOpenPalette?: () => void; pill?: boolean }) {
  const railOpen = useRailShown();
  const editorOpen = useUi((s) => s.editor !== null);
  const active = useUi((s) => s.active);
  const isSession = useSessions((s) => hasTab(s.sessions, active));
  const viewsOpen = usePaneOpen(active);
  const ctx = useSideCtx(active);
  // A split view's panes draw neither (owner R4): the toggles grey and say why.
  const inView = useInShownView(active);
  return (
    <>
      {pill && <SearchPill onOpenPalette={onOpenPalette} />}
      <SyncButton />
      <Bell />
      <IconButton
        icon="settings"
        label="Settings"
        shortcut={keyOf("Settings")}
        bar
        className="bar-btn"
        data-tour="settings"
        aria-pressed={active === "tool:settings"}
        onClick={() => useUi.getState().openTool("tool:settings")}
      />
      <IconButton
        icon="panelSplit"
        label="Views"
        shortcut={inView ? SIDE_NOTE : "side pane"}
        bar
        className="bar-btn"
        aria-pressed={viewsOpen}
        disabled={!isSession || inView}
        onClick={() => togglePane(ctx)}
      />
      <IconButton
        icon="panelRight"
        label="Rail"
        // The flyover hides the rail; the tooltip says why the toggle is off.
        shortcut={editorOpen ? "Close the editor to show the rail" : inView ? RAIL_NOTE : "⌘I / Ctrl+Alt+I"}
        bar
        className="bar-btn"
        aria-pressed={railOpen}
        disabled={editorOpen || inView}
        onClick={toggleRail}
      />
    </>
  );
}
