import { useRef, type KeyboardEvent } from "react";
import { useSessions } from "../state/sessions";
import "./app.css";

export const HOSTS = "hosts";
export const TOOLS = { "tool:keychain": "Keychain" } as const;
export type ToolId = keyof typeof TOOLS;
const IS_MAC = /Mac/i.test(navigator.platform);
const STATE_LABEL = { connecting: "connecting", up: "connected", closed: "closed" } as const;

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

export function Tabs({
  active,
  onSelect,
  onOpenPalette,
  tools = [],
  onCloseTool,
}: {
  active: string;
  onSelect: (id: string) => void;
  onOpenPalette?: () => void;
  tools?: ToolId[];
  onCloseTool?: (id: ToolId) => void;
}) {
  const sessions = useSessions((s) => s.sessions);
  const close = useSessions((s) => s.close);
  const list = useRef<HTMLDivElement>(null);
  const ids = Object.keys(sessions);

  function closeTab(id: string) {
    const wasActive = active === id;
    if (wasActive) onSelect(HOSTS);
    if (id in TOOLS) onCloseTool?.(id as ToolId);
    else close(id);
    if (wasActive) setTimeout(() => document.getElementById("tab-hosts")?.focus(), 0);
  }
  function onKey(e: KeyboardEvent) {
    if (!list.current) return;
    const tabs = [...list.current.querySelectorAll<HTMLElement>('[role="tab"]')];
    const i = tabs.findIndex((x) => x === document.activeElement);
    const to = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: tabs.length - 1 }[e.key];
    if (to === undefined || i < 0) return;
    e.preventDefault();
    const t = tabs[(to + tabs.length) % tabs.length];
    const tab = t?.dataset.tab;
    if (!t || tab === undefined) return;
    t.focus();
    onSelect(tab);
  }

  return (
    <div className="tabbar">
      {/* oxlint-disable-next-line jsx-a11y/interactive-supports-focus -- roving tabindex: each tab is focusable, the tablist itself is not (APG tabs) */}
      <div className="tablist" role="tablist" aria-label="Tabs" ref={list} onKeyDown={onKey}>
        <button
          role="tab"
          id="tab-hosts"
          data-tab={HOSTS}
          aria-selected={active === HOSTS}
          aria-controls="panel-hosts"
          tabIndex={active === HOSTS ? 0 : -1}
          className="tab"
          onClick={() => onSelect(HOSTS)}
        >
          <svg
            width="14"
            height="14"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            aria-hidden="true"
          >
            <path d="M3 11l9-7 9 7v9H3z" />
          </svg>
          Hosts
        </button>
        {tools.map((id) => (
          <span
            key={id}
            className="tab-wrap"
            data-active={active === id}
            onAuxClick={(e) => {
              if (e.button === 1) closeTab(id);
            }}
          >
            <button
              role="tab"
              id={`tab-${id}`}
              data-tab={id}
              aria-selected={active === id}
              aria-controls={`panel-${id}`}
              tabIndex={active === id ? 0 : -1}
              className="tab"
              onClick={() => onSelect(id)}
            >
              {TOOLS[id]}
            </button>
            <button className="tab-x" aria-label={`Close ${TOOLS[id]}`} onClick={() => closeTab(id)}>
              ×
            </button>
          </span>
        ))}
        {ids.map((id) => (
          <span
            key={id}
            className="tab-wrap"
            data-active={active === id}
            onAuxClick={(e) => {
              if (e.button === 1) closeTab(id);
            }}
          >
            <button
              role="tab"
              id={`tab-${id}`}
              data-tab={id}
              aria-selected={active === id}
              aria-controls={`panel-${id}`}
              tabIndex={active === id ? 0 : -1}
              className="tab"
              onClick={() => onSelect(id)}
            >
              <span className="dot" data-state={sessions[id].state} aria-hidden="true" />
              {sessions[id].title} <span className="sr">({STATE_LABEL[sessions[id].state]})</span>
            </button>
            <button className="tab-x" aria-label={`Close ${sessions[id].title}`} onClick={() => closeTab(id)}>
              ×
            </button>
          </span>
        ))}
      </div>
      <button className="palette-btn" aria-label="Open command palette" onClick={onOpenPalette}>
        Search or connect <kbd>{IS_MAC ? "⌘K" : "Ctrl+K"}</kbd>
      </button>
    </div>
  );
}
