import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useShallow } from "zustand/shallow";
import { THEMES, termFrame, type ThemeId } from "../features/terminal/themes";
import { isTabPinned, tabIds, useSessions } from "../state/sessions";
import { tabOrder } from "../state/tabs";
import { claimMenu, releaseMenu, viaBackdrop } from "./menus";
import { isMenuKey } from "./ItemMenu";
import { CLOSE_KEY, IS_MAC } from "./platform";
import { RouteCard, type Leave } from "./RouteCard";
import { enterCard, staysWithCard } from "./RouteEdit";
import { TabMenu, type TabMenuTarget } from "./TabMenu";
import { MoreTabs } from "./MoreTabs";
import { useTabOverflow } from "./tabFit";
import { useStripMenu } from "./StripMenu";
import { VaultMenu } from "../features/vaults/VaultMenu";
import { TabFace, progressFill, useSessionView, type TabFaceProps } from "./tabView";
import { MARK_LABEL } from "./sessionMarks";
import { isPickClick, stripDrop, togglePick } from "../features/split/split";
import { PickNum, pickHandlers, useSplitFace, type SplitFace } from "../features/split/pickFace";
import "./app.css";
import { Icon, IconButton } from "./icons";

export const HOSTS = "hosts";
export const TOOLS = {
  "tool:keychain": "Keychain",
  "tool:snippets": "Snippets",
  "tool:tunnels": "Tunnels",
  "tool:run": "Run",
  "tool:settings": "Settings",
  "tool:vault": "Vault",
  "tool:sync": "Sync center",
} as const;
export type ToolId = keyof typeof TOOLS;
export const isToolId = (id: string): id is ToolId => Object.prototype.hasOwnProperty.call(TOOLS, id);
/** Keychain is a fixed tab beside Hosts, for the open vault (owner R1): always there, never closed. */
export const KEYCHAIN = "tool:keychain" satisfies ToolId;
/** Hosts and Keychain: the fixed tabs (no ×; Ctrl+W, middle-click and the palette's Close tab leave them). */
export const isFixedTab = (id: string) => id === HOSTS || id === KEYCHAIN;
/** The strip's order, for the strip and Ctrl+Tab alike: Hosts, Keychain, the pinned tabs, the open tools, then the
 * other tabs. `ids` is `tabOrder` (pinned first), `pinned` how many of them are pinned. */
export const stripOrder = (ids: readonly string[], pinned: number, tools: readonly ToolId[]) => [
  HOSTS,
  KEYCHAIN,
  ...ids.slice(0, pinned),
  ...tools,
  ...ids.slice(pinned),
];

/** Cmd+1 on macOS, Ctrl+1 elsewhere. */
export const isHostsShortcut = (e: globalThis.KeyboardEvent) =>
  e.key === "1" && (IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey);

/** Ctrl+Tab (Ctrl+Shift+Tab back) on every platform, as in browsers. */
export const isNextTabShortcut = (e: globalThis.KeyboardEvent) =>
  e.key === "Tab" && e.ctrlKey && !e.metaKey && !e.altKey;

/** Cmd+I on macOS, Ctrl+Alt+I elsewhere (Ctrl+Shift+I opens the webview devtools). */
export const isRailShortcut = (e: globalThis.KeyboardEvent) =>
  e.key.toLowerCase() === "i" && (IS_MAC ? e.metaKey && !e.ctrlKey && !e.altKey : e.ctrlKey && e.altKey && !e.metaKey);

/** Cmd+K on macOS. Elsewhere Ctrl+K, except in the terminal (readline kill-line), where only Ctrl+Shift+K opens it. */
export const isPaletteShortcut = (e: globalThis.KeyboardEvent, inTerminal = false) =>
  e.key.toLowerCase() === "k" &&
  (IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey && (e.shiftKey || !inTerminal));

/** Cmd+W on macOS. Elsewhere Ctrl+W, except in the terminal (readline delete-word), where only Ctrl+Shift+W closes. */
export const isCloseTabShortcut = (e: globalThis.KeyboardEvent, inTerminal = false) =>
  e.key.toLowerCase() === "w" &&
  !e.altKey &&
  (IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey && (e.shiftKey || !inTerminal));

type Peek = { id: string; top: number; left: number };

export function Tabs({
  active,
  onSelect,
  onActivate = onSelect,
  onClose,
  onNew,
  tools = [],
}: {
  active: string;
  /** Keyboard selection (arrows, Home/End). */
  onSelect: (id: string) => void;
  /** Pointer click or Enter/Space on a tab; defaults to onSelect. */
  onActivate?: (id: string) => void;
  onClose: (id: string) => void;
  onNew?: () => void;
  tools?: readonly ToolId[];
}) {
  // Tab ids only (pinned first): each SessionTab selects its own session, so one session's events re-render one tab (P-02).
  const ids = useSessions(useShallow((s) => tabOrder(s.sessions)));
  const pinned = useSessions(useShallow((s) => tabIds(s.sessions).filter((id) => isTabPinned(s.sessions, id))));
  const rest = ids.slice(pinned.length);
  const order = stripOrder(ids, pinned.length, tools);
  // Tabs that do not fit before the title-bar actions sit in "+N", mounted but out of the strip.
  const { strip, hidden } = useTabOverflow(order, active);
  const over = (id: string) => hidden.includes(id);
  // The tab whose context menu is (or was last) open; kept after closing so focus can return to it.
  const [menu, setMenu] = useState<TabMenuTarget | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const closeMenu = () => setMenuOpen(false);
  // R-05: unmounted while its menu is open, it gives the menu registry back.
  useEffect(() => (menuOpen ? () => releaseMenu("tabs") : undefined), [menuOpen]);
  const list = useRef<HTMLDivElement>(null);
  const stripMenu = useStripMenu(onNew);
  const [peek, setPeek] = useState<Peek | null>(null);
  // Fixed position from the tab's rect: the scrolling tablist would clip an absolute child.
  const show = (id: string, el: Element | null) => {
    const r = el?.getBoundingClientRect();
    // Whole pixels: a tab after a fractional-width one starts off the pixel grid.
    if (r) setPeek({ id, top: Math.round(r.bottom + 4), left: Math.round(r.left) });
  };
  // Not while the pointer or focus moves between the tab and its card (its pencils, owner 2026-12-05).
  const hide = (e?: Leave) => setPeek((p) => (p && staysWithCard(e?.relatedTarget, p.id) ? p : null));
  // Esc dismisses the card wherever focus is, including when the mouse opened it (WCAG 1.4.13).
  const peeking = peek !== null;
  useEffect(() => {
    if (!peeking) return;
    const onEsc = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") setPeek(null);
    };
    document.addEventListener("keydown", onEsc);
    return () => document.removeEventListener("keydown", onEsc);
  }, [peeking]);

  function onKey(e: KeyboardEvent) {
    if (!list.current) return;
    const tabs = [...list.current.querySelectorAll<HTMLElement>('.tab-wrap:not([data-over]) [role="tab"]')];
    const i = tabs.findIndex((x) => x === document.activeElement);
    // The tab, or its ×, has focus: the menu keys open that tab's menu.
    const wrap = document.activeElement?.closest(".tab-wrap");
    const focused = wrap?.querySelector<HTMLElement>('[role="tab"]')?.dataset.tab;
    if (isMenuKey(e) && focused && ids.includes(focused)) {
      e.preventDefault();
      openMenu(focused, true);
      return;
    }
    // Down, toward the card under the tab: into its first pencil (Esc comes back).
    if (
      e.key === "ArrowDown" &&
      focused &&
      ids.includes(focused) &&
      enterCard(focused, () => show(focused, wrap ?? null))
    ) {
      e.preventDefault();
      return;
    }
    const to = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: tabs.length - 1 }[e.key];
    if (to === undefined || i < 0) return;
    e.preventDefault();
    const t = tabs[(to + tabs.length) % tabs.length];
    const tab = t?.dataset.tab;
    if (!t || tab === undefined) return;
    t.focus();
    onSelect(tab);
  }

  function openMenu(id: string, byKey = false) {
    hide();
    claimMenu("tabs", closeMenu);
    setMenu({ id, byKey });
    setMenuOpen(true);
  }
  // A tab's own click (and Enter/Space, which click it) activates; arrows select through onKey above.
  const common = (id: string) => ({
    id,
    active: active === id,
    over: over(id),
    onSelect: onActivate,
    onClose: () => onClose(id),
  });
  const session = (id: string) => (
    <SessionTab
      key={id}
      {...common(id)}
      describedBy={peek?.id === id ? `route-${id}-text` : undefined}
      onPeek={(el) => !menuOpen && show(id, el)}
      onUnpeek={hide}
      onMenu={() => openMenu(id)}
    />
  );
  const lastPinned = pinned[pinned.length - 1];
  return (
    // oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- a right-click on the strip's empty area is a pointer shortcut; the palette has "Move tabs to the left" (A-09)
    <div className="tabstrip" ref={strip} data-tauri-drag-region onContextMenu={stripMenu.onContextMenu}>
      <VaultMenu className="vault-switch" />
      {/* oxlint-disable-next-line jsx-a11y/interactive-supports-focus -- roving tabindex: each tab is focusable, the tablist itself is not (APG tabs) */}
      <div className="tablist" role="tablist" aria-label="Tabs" ref={list} onKeyDown={onKey} {...stripDrop}>
        <Tab {...common(HOSTS)} onClose={undefined} label="Hosts" name="Hosts" lead={<HomeIcon />} />
        <Tab {...common(KEYCHAIN)} onClose={undefined} label="Keychain" name="Keychain" lead={toolIcon(KEYCHAIN)} />
        {pinned.map(session)}
        {lastPinned && <span className="tab-divider" aria-hidden="true" data-over={over(lastPinned) || undefined} />}
        {tools.map((id) => (
          <Tab key={id} {...common(id)} label={TOOLS[id]} lead={toolIcon(id)} />
        ))}
        {rest.map(session)}
      </div>
      <MoreTabs
        hidden={hidden}
        tool={(id) => (isToolId(id) ? { label: TOOLS[id], lead: toolIcon(id) } : null)}
        onActivate={onActivate}
        onMenu={openMenu}
      />
      <IconButton icon="add" label="New tab" bar className="new-tab" onClick={onNew} />
      <TabMenu
        menu={menu}
        open={menuOpen}
        onOpenChange={(o) => {
          if (!o) releaseMenu("tabs");
          setMenuOpen(o);
        }}
        pinned={pinned}
        order={order}
        onClose={onClose}
      />
      {stripMenu.menu}
      {peek && !menuOpen && ids.includes(peek.id) && (
        <RouteCard id={`route-${peek.id}`} tabId={peek.id} top={peek.top} left={peek.left} onLeave={hide} />
      )}
    </div>
  );
}

const toolIcon = (id: ToolId) =>
  id === "tool:settings" ? <Icon name="settings" /> : id === KEYCHAIN ? <Icon name="key" /> : undefined;

type TabProps = TabFaceProps & {
  id: string;
  active: boolean;
  /** In "+N": kept mounted (and measured) but out of the strip. */
  over?: boolean;
  /** Accessible name when the content alone would run words together (status dot + title + env). */
  name?: string;
  /** A session tab's terminal theme: while active, the tab takes its frame and merges into the terminal. */
  termTheme?: ThemeId;
  describedBy?: string;
  onSelect: (id: string) => void;
  onClose?: () => void;
  onPeek?: (el: Element | null) => void;
  onUnpeek?: (e?: Leave) => void;
  onMenu?: () => void;
  /** A session tab's part in splitting the screen: its pick number (0: not picked), lit while in the view on screen. */
  split?: SplitFace & { colour: string };
};

/** A session's tab (tabView's useSessionView): a pinned tab shows a pin and has no ×. */
function SessionTab({
  onClose,
  ...p
}: Readonly<Omit<TabProps, "label" | "program" | "lead" | "env" | "name" | "termTheme" | "attention" | "broadcast">>) {
  const v = useSessionView(p.id, p.active);
  const split = useSplitFace(p.id);
  if (!v) return null;
  const { pinned, colour, ...face } = v;
  return (
    <Tab
      {...p}
      {...face}
      name={[
        face.name,
        face.done && MARK_LABEL.done.toLowerCase(),
        split.picked && `picked ${split.picked}`,
        split.lit && "in split view",
      ]
        .filter(Boolean)
        .join(", ")}
      split={{ ...split, colour }}
      onClose={pinned ? undefined : onClose}
    />
  );
}

function Tab({
  id,
  active,
  over,
  name,
  termTheme,
  describedBy,
  onSelect,
  onClose,
  onPeek,
  onUnpeek,
  onMenu,
  split,
  ...face
}: Readonly<TabProps>) {
  return (
    <span
      className="tab-wrap"
      data-active={active}
      data-lit={split?.lit || undefined}
      data-over={over || undefined}
      // Inactive terminal tabs keep the app's tab style; only the active one takes the terminal's token set.
      data-term-scheme={active && termTheme ? THEMES[termTheme].scheme : undefined}
      data-prog={face.percent != null ? face.progress : undefined}
      style={{ ...(termTheme && termFrame(termTheme)), ...progressFill(face.percent) }}
    >
      <button
        role="tab"
        id={`tab-${id}`}
        data-tab={id}
        aria-selected={active}
        aria-controls={`panel-${id}`}
        aria-label={name}
        // Hosts and Keychain go icon-only in a narrow window (tabbar.css): their tooltip names them.
        title={isFixedTab(id) ? face.label : undefined}
        aria-describedby={describedBy}
        // oxlint-disable-next-line jsx-a11y/role-supports-aria-props -- ARIA 1.3 aria-description (ruling P23); the rule's table predates it
        aria-description={face.attention ? "Waiting for your answer" : undefined}
        tabIndex={active ? 0 : -1}
        className="tab"
        {...(split && pickHandlers(id))}
        onClick={(e) => (split && isPickClick(e) ? togglePick(id) : onSelect(id))}
        onAuxClick={(e) => {
          if (e.button === 1) onClose?.();
        }}
        onContextMenu={(e) => {
          if (viaBackdrop(e)) return;
          // Hosts and tool tabs have no menu, nor the browser's.
          e.preventDefault();
          onMenu?.();
        }}
        onMouseEnter={(e) => onPeek?.(e.currentTarget.parentElement)}
        onMouseLeave={onUnpeek}
        onFocus={(e) => onPeek?.(e.currentTarget.parentElement)}
        onBlur={onUnpeek}
      >
        <TabFace {...face} />
        {split && split.picked > 0 && <PickNum n={split.picked} colour={split.colour} />}
      </button>
      {onClose && (
        <IconButton
          icon="close"
          label={`Close ${face.label}`}
          shortcut={CLOSE_KEY}
          bar
          className="tab-x"
          // In "+N" it is out of sight; never a Tab stop.
          tabIndex={over ? -1 : undefined}
          onClick={onClose}
        />
      )}
    </span>
  );
}

const HomeIcon = () => (
  <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
    <path d="M2 6.5 7 2.5l5 4V12H2z" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
  </svg>
);
