import { Menu } from "@base-ui/react/menu";
import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useShallow } from "zustand/shallow";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { tabOrder } from "../state/tabs";
import { IS_MAC } from "./platform";
import { RouteCard } from "./RouteCard";
import { STATUS_LABEL, envTag, sessionStatus } from "./tabInfo";
import "./app.css";

export const HOSTS = "hosts";
export const TOOLS = { "tool:keychain": "Keychain", "tool:settings": "Settings" } as const;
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
const CLOSE_KEY = IS_MAC ? "⌘W" : "Ctrl+W";

export function Tabs({
  active,
  onSelect,
  onClose,
  onNew,
  tools = [],
}: {
  active: string;
  onSelect: (id: string) => void;
  onClose: (id: string) => void;
  onNew?: () => void;
  tools?: readonly ToolId[];
}) {
  // Ids only (pinned first): each SessionTab selects its own session, so one session's events re-render one tab (P-02).
  const ids = useSessions(useShallow((s) => tabOrder(s.sessions)));
  const pinned = useSessions(useShallow((s) => Object.keys(s.sessions).filter((id) => s.sessions[id]?.pinned)));
  const rest = ids.slice(pinned.length);
  // The tab whose context menu is (or was last) open; kept after closing so focus can return to it.
  const [menu, setMenu] = useState<string | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const menuByKey = useRef(false);
  const popup = useRef<HTMLDivElement>(null);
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
    menuByKey.current = byKey;
    hide();
    setMenu(id);
    setMenuOpen(true);
  }
  // Visual order, for Close other tabs / Close tabs to the right; pinned tabs are never closed by either.
  const order = [...pinned, ...tools, ...rest];
  const closeAll = (xs: string[]) => xs.filter((x) => !pinned.includes(x)).forEach(onClose);
  const common = (id: string) => ({ id, active: active === id, onSelect, onClose: () => onClose(id) });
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
      <Menu.Root
        open={menuOpen}
        onOpenChange={setMenuOpen}
        // Opened from the keyboard (no trigger to press): start on the first item, as a trigger's menu does.
        onOpenChangeComplete={(o) => {
          if (o && menuByKey.current) popup.current?.querySelector<HTMLElement>('[role="menuitem"]')?.focus();
        }}
      >
        <Menu.Portal>
          <Menu.Positioner
            className="tab-menu-pos"
            anchor={() => (menu ? (document.getElementById(`tab-${menu}`)?.parentElement ?? null) : null)}
            side="bottom"
            align="start"
            sideOffset={2}
            collisionPadding={4}
          >
            <Menu.Popup
              ref={popup}
              className="tab-menu"
              aria-label="Tab actions"
              finalFocus={() => (menu ? (document.getElementById(`tab-${menu}`) ?? true) : true)}
            >
              {menu && (
                <>
                  <Menu.Item
                    className="tab-mi"
                    onClick={() => useSessions.getState().setPinned(menu, !pinned.includes(menu))}
                  >
                    {pinned.includes(menu) ? "Unpin tab" : "Pin tab"}
                  </Menu.Item>
                  <Menu.Separator className="tab-menu-sep" />
                  <Menu.Item className="tab-mi" disabled={pinned.includes(menu)} onClick={() => onClose(menu)}>
                    Close tab<kbd>{CLOSE_KEY}</kbd>
                  </Menu.Item>
                  <Menu.Item className="tab-mi" onClick={() => closeAll(order.filter((x) => x !== menu))}>
                    Close other tabs
                  </Menu.Item>
                  <Menu.Item className="tab-mi" onClick={() => closeAll(order.slice(order.indexOf(menu) + 1))}>
                    Close tabs to the right
                  </Menu.Item>
                </>
              )}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
      {peek && !menuOpen && ids.includes(peek.id) && (
        <RouteCard id={`route-${peek.id}`} sessionId={peek.id} top={peek.top} left={peek.left} />
      )}
    </>
  );
}

type TabProps = {
  id: string;
  label: string;
  active: boolean;
  lead?: ReactNode;
  env?: "PROD" | "STG" | null;
  /** Accessible name when the content alone would run words together (status dot + title + env). */
  name?: string;
  terminal?: boolean;
  describedBy?: string;
  onSelect: (id: string) => void;
  onClose?: () => void;
  onPeek?: (el: Element | null) => void;
  onUnpeek?: () => void;
  onMenu?: () => void;
};

/** A session's tab: selects only its own session and its host's env tag. A pinned tab shows a pin and has no ×. */
function SessionTab({ onClose, ...p }: Readonly<Omit<TabProps, "label" | "lead" | "env" | "name" | "terminal">>) {
  const s = useSessions((x) => x.sessions[p.id]);
  const hostId = s?.hostId;
  const env = useHosts((h) => {
    const host = hostId ? h.hosts.find((x) => x.id === hostId) : undefined;
    return host ? envTag(host.tags) : null;
  });
  if (!s) return null;
  const st = sessionStatus(s);
  return (
    <Tab
      {...p}
      onClose={s.pinned ? undefined : onClose}
      terminal
      label={s.title}
      lead={
        <>
          {s.pinned && <PinIcon />}
          <span className="dot" role="img" aria-label={STATUS_LABEL[st]} data-state={st} />
        </>
      }
      env={env}
      name={[s.pinned && "Pinned", STATUS_LABEL[st], s.title, env].filter(Boolean).join(" ")}
    />
  );
}

function Tab({
  id,
  label,
  active,
  lead,
  env,
  name,
  terminal,
  describedBy,
  onSelect,
  onClose,
  onPeek,
  onUnpeek,
  onMenu,
}: Readonly<TabProps>) {
  return (
    <span className="tab-wrap" data-active={active} data-terminal={terminal || undefined}>
      <button
        role="tab"
        id={`tab-${id}`}
        data-tab={id}
        aria-selected={active}
        aria-controls={`panel-${id}`}
        aria-label={name}
        aria-describedby={describedBy}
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
        {env && (
          <span className="env" data-env={env}>
            {env}
          </span>
        )}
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
      d="M7.5 1.5l3 3-2 1-2.2 2.2.2 2.3-1 .5L3.5 7 1.5 9.5M4.5 5.5 6 3.5l1.5-2"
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
