import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useShallow } from "zustand/shallow";
import { useLocalInfo } from "../features/local/local";
import { useHostOs } from "../features/os/osCache";
import { osGlyph, osName } from "../features/os/osGlyph";
import { OsMark } from "../features/os/OsGlyph";
import { conflictCount, useFiles } from "../features/files/useSftp";
import { THEMES, termFrame, type ThemeId } from "../features/terminal/themes";
import { useTermTheme } from "../features/terminal/useTermTheme";
import { useHosts } from "../state/hosts";
import { useBroadcast } from "../features/panes/Broadcast";
import { useFocused } from "../features/panes/panes";
import { isTabPinned, tabIds, useSessions } from "../state/sessions";
import { tabOrder } from "../state/tabs";
import { CLOSE_KEY, IS_MAC } from "./platform";
import { RouteCard } from "./RouteCard";
import { TabMenu, type TabMenuTarget } from "./TabMenu";
import { STATUS_LABEL, envTag, sessionStatus, useProgramTitle } from "./tabInfo";
import "./app.css";

export const HOSTS = "hosts";
export const TOOLS = {
  "tool:keychain": "Keychain",
  "tool:snippets": "Snippets",
  "tool:tunnels": "Tunnels",
  "tool:run": "Run",
  "tool:settings": "Settings",
} as const;
export type ToolId = keyof typeof TOOLS;
export const isToolId = (id: string): id is ToolId => Object.prototype.hasOwnProperty.call(TOOLS, id);

/** Cmd+1 on macOS, Ctrl+1 elsewhere. */
export const isHostsShortcut = (e: globalThis.KeyboardEvent) =>
  e.key === "1" && (IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey);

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
  // The tab whose context menu is (or was last) open; kept after closing so focus can return to it.
  const [menu, setMenu] = useState<TabMenuTarget | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const list = useRef<HTMLDivElement>(null);
  const [peek, setPeek] = useState<Peek | null>(null);
  // Fixed position from the tab's rect: the scrolling tablist would clip an absolute child.
  const show = (id: string, el: Element | null) => {
    const r = el?.getBoundingClientRect();
    if (r) setPeek({ id, top: r.bottom + 4, left: r.left });
  };
  const hide = () => setPeek(null);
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
    const tabs = [...list.current.querySelectorAll<HTMLElement>('[role="tab"]')];
    const i = tabs.findIndex((x) => x === document.activeElement);
    const focused = tabs[i]?.dataset.tab;
    if ((e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) && focused && ids.includes(focused)) {
      e.preventDefault();
      openMenu(focused, true);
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
    setMenu({ id, byKey });
    setMenuOpen(true);
  }
  // A tab's own click (and Enter/Space, which click it) activates; arrows select through onKey above.
  const common = (id: string) => ({ id, active: active === id, onSelect: onActivate, onClose: () => onClose(id) });
  const session = (id: string) => (
    <SessionTab
      key={id}
      {...common(id)}
      describedBy={peek?.id === id ? `route-${id}` : undefined}
      onPeek={(el) => !menuOpen && show(id, el)}
      onUnpeek={hide}
      onMenu={() => openMenu(id)}
    />
  );
  return (
    <>
      {/* oxlint-disable-next-line jsx-a11y/interactive-supports-focus -- roving tabindex: each tab is focusable, the tablist itself is not (APG tabs) */}
      <div
        className="tablist"
        role="tablist"
        aria-label="Tabs"
        ref={list}
        onKeyDown={onKey}
        onScroll={hide}
        // The strip's scrollbar is hidden (it would not fit the 40px bar), so a vertical wheel scrolls it sideways.
        onWheel={(e) => {
          if (list.current) list.current.scrollLeft += e.deltaY;
        }}
      >
        <Tab {...common(HOSTS)} onClose={undefined} label="Hosts" lead={<HomeIcon />} />
        {pinned.map(session)}
        {pinned.length > 0 && <span className="tab-divider" aria-hidden="true" />}
        {tools.map((id) => (
          <Tab key={id} {...common(id)} label={TOOLS[id]} lead={id === "tool:settings" ? <GearIcon /> : undefined} />
        ))}
        {rest.map(session)}
      </div>
      <button className="bar-btn new-tab" aria-label="New tab" title="New tab" onClick={onNew}>
        <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
          <path d="M6 2v8M2 6h8" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
        </svg>
      </button>
      <TabMenu
        menu={menu}
        open={menuOpen}
        onOpenChange={setMenuOpen}
        pinned={pinned}
        order={[...pinned, ...tools, ...rest]}
        onClose={onClose}
      />
      {peek && !menuOpen && ids.includes(peek.id) && (
        <RouteCard id={`route-${peek.id}`} tabId={peek.id} top={peek.top} left={peek.left} />
      )}
    </>
  );
}

type TabProps = {
  id: string;
  label: string;
  /** What the session is running, after the label in dim text; it truncates before the label does. */
  program?: string | null;
  active: boolean;
  lead?: ReactNode;
  env?: "PROD" | "STG" | null;
  /** Accessible name when the content alone would run words together (status dot + title + env). */
  name?: string;
  /** A session tab's terminal theme: while active, the tab takes its frame and merges into the terminal. */
  termTheme?: ThemeId;
  describedBy?: string;
  /** Broadcast input is on in this tab: a "Broadcast" tag in the attention amber. */
  broadcast?: boolean;
  /** A background tab waits on the user (P23: a transfer conflict): an amber dot and a description. */
  attention?: boolean;
  onSelect: (id: string) => void;
  onClose?: () => void;
  onPeek?: (el: Element | null) => void;
  onUnpeek?: () => void;
  onMenu?: () => void;
};

/**
 * A session's tab: selects only its focused pane's session and its host's env tag. A pinned tab shows a pin and has no ×.
 * A broadcasting tab shows a "Broadcast" tag.
 * A known OS replaces the status dot with its glyph, the state riding on it as a badge; unknown keeps the plain dot.
 */
function SessionTab({
  onClose,
  ...p
}: Readonly<Omit<TabProps, "label" | "program" | "lead" | "env" | "name" | "termTheme" | "attention" | "broadcast">>) {
  // A split tab shows its focused pane; attention and pinned belong to the tab.
  const sid = useFocused(p.id) ?? p.id;
  const s = useSessions((x) => x.sessions[sid]);
  const pinned = useSessions((x) => isTabPinned(x.sessions, p.id));
  const broadcast = useBroadcast(p.id).length > 0;
  const waiting = useFiles((x) => conflictCount(x.rows, p.id) > 0);
  const program = useProgramTitle(sid);
  const termTheme = useTermTheme(sid, null);
  const hostId = s?.hostId;
  const env = useHosts((h) => {
    const host = hostId ? h.hosts.find((x) => x.id === hostId) : undefined;
    return host ? envTag(host.tags) : null;
  });
  const cached = useHostOs(hostId);
  const localOs = useLocalInfo((x) => x.info?.os ?? null);
  if (!s) return null;
  const st = sessionStatus(s);
  const os = s.target.local ? localOs : (s.os ?? cached ?? null);
  const glyph = osGlyph(os);
  const osText = os && glyph.shape !== "unknown" ? osName(os) : null;
  const state = STATUS_LABEL[st];
  return (
    <Tab
      {...p}
      onClose={pinned ? undefined : onClose}
      termTheme={termTheme}
      attention={waiting && !p.active}
      label={s.title}
      // A pinned tab stays compact: its program shows on hover (the route card) and in its name only.
      program={pinned ? null : program}
      lead={
        <>
          {pinned && <PinIcon />}
          {osText ? (
            <OsMark glyph={glyph} label={`${osText}, ${state.toLowerCase()}`} state={st} />
          ) : (
            <span className="dot" role="img" aria-label={state} data-state={st} />
          )}
        </>
      }
      env={env}
      broadcast={broadcast}
      name={
        osText || program
          ? [pinned && "Pinned", s.title, program, osText, state.toLowerCase(), env].filter(Boolean).join(", ") +
            (broadcast ? ", broadcast on" : "")
          : [pinned && "Pinned", state, s.title, env, broadcast && "Broadcast"].filter(Boolean).join(" ")
      }
    />
  );
}

function Tab({
  id,
  label,
  program,
  active,
  lead,
  env,
  name,
  termTheme,
  describedBy,
  attention,
  broadcast,
  onSelect,
  onClose,
  onPeek,
  onUnpeek,
  onMenu,
}: Readonly<TabProps>) {
  return (
    <span
      className="tab-wrap"
      data-active={active}
      // Inactive terminal tabs keep the app's tab style; only the active one takes the terminal's token set.
      data-term-scheme={active && termTheme ? THEMES[termTheme].scheme : undefined}
      style={termTheme && termFrame(termTheme)}
    >
      <button
        role="tab"
        id={`tab-${id}`}
        data-tab={id}
        aria-selected={active}
        aria-controls={`panel-${id}`}
        aria-label={name}
        aria-describedby={describedBy}
        // oxlint-disable-next-line jsx-a11y/role-supports-aria-props -- ARIA 1.3 aria-description (ruling P23); the rule's table predates it
        aria-description={attention ? "Waiting for your answer" : undefined}
        tabIndex={active ? 0 : -1}
        className="tab"
        onClick={() => onSelect(id)}
        onAuxClick={(e) => {
          if (e.button === 1) onClose?.();
        }}
        onContextMenu={(e) => {
          if (!onMenu) return;
          e.preventDefault();
          onMenu();
        }}
        onMouseEnter={(e) => onPeek?.(e.currentTarget.parentElement)}
        onMouseLeave={onUnpeek}
        onFocus={(e) => onPeek?.(e.currentTarget.parentElement)}
        onBlur={onUnpeek}
      >
        {lead}
        <span className="tab-name">{label}</span>
        {program && <span className="tab-prog">· {program}</span>}
        {env && (
          <span className="env" data-env={env}>
            {env}
          </span>
        )}
        {broadcast && <span className="env tab-bc">Broadcast</span>}
        {attention && <span className="tab-attn" aria-hidden="true" />}
      </button>
      {onClose && (
        <button className="tab-x" aria-label={`Close ${label}`} title={`Close tab (${CLOSE_KEY})`} onClick={onClose}>
          <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
            <path d="M2 2l6 6M8 2 2 8" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
          </svg>
        </button>
      )}
    </span>
  );
}

const HomeIcon = () => (
  <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
    <path d="M2 6.5 7 2.5l5 4V12H2z" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
  </svg>
);

const PinIcon = () => (
  <svg className="tab-pin" width="12" height="12" viewBox="0 0 12 12" role="img" aria-label="Pinned">
    <path
      // A vertical push-pin: flat head bar, tapered body flaring to a collar, needle; caps stay >= 1px inside the box.
      d="M3.5 1.6h5M4.5 1.6v2.9l-2 2h7l-2-2v-2.9M6 6.5v3.9"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.2"
      strokeLinejoin="round"
      strokeLinecap="round"
    />
  </svg>
);

const GearIcon = () => (
  <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
    <circle cx="7" cy="7" r="2" fill="none" stroke="currentColor" strokeWidth="1.3" />
    <path
      d="M7 1.5v1.6M7 10.9v1.6M1.5 7h1.6M10.9 7h1.6M3.1 3.1l1.1 1.1M9.8 9.8l1.1 1.1M3.1 10.9l1.1-1.1M9.8 4.2l1.1-1.1"
      stroke="currentColor"
      strokeWidth="1.3"
      strokeLinecap="round"
    />
  </svg>
);
