import { Dialog } from "@base-ui/react/dialog";
import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { listCommands } from "./commands";
import { fuzzy } from "./fuzzy";
import { DIALOG_MODAL } from "../prompts/dialog";
import "./palette.css";

type Item = {
  id: string;
  section: "Quick connect" | "Hosts" | "Actions";
  label: string;
  shortcut?: string;
  run: () => void | Promise<unknown>;
};

/** Mirrors `parse_quick` in src-tauri/src/commands/session.rs: `[user@]host[:port]`, `[v6]` brackets, port 1-65535, one `@`. */
export function isQuick(s: string): boolean {
  if (!s || /\s/.test(s)) return false;
  const at = s.split("@");
  if (at.length > 2 || (at.length === 2 && !at[0])) return false;
  const rest = at[at.length - 1] ?? "";
  let host: string | undefined, port: string | undefined;
  if (rest.startsWith("[")) {
    const m = /^\[([^\]]*)\](?::(.*))?$/.exec(rest);
    if (!m) return false;
    [, host, port] = m;
  } else {
    const c = rest.indexOf(":");
    [host, port] = c < 0 ? [rest, undefined] : [rest.slice(0, c), rest.slice(c + 1)];
  }
  if (!host) return false;
  return port === undefined || (/^\d+$/.test(port) && +port >= 1 && +port <= 65535);
}
const isBareHost = (q: string) => q === "localhost" || (/^[A-Za-z0-9.-]+$/.test(q) && /[.-]/.test(q));
const CAP = 50;

const rank = <T,>(xs: T[], score: (x: T) => number | null) =>
  xs
    .flatMap((x) => {
      const s = score(x);
      return s === null ? [] : [{ x, s }];
    })
    .sort((a, b) => b.s - a.s)
    .map((r) => r.x);

export function buildItems(q: string, hosts: ReturnType<typeof useHosts.getState>["hosts"]): Item[] {
  const hostItems = rank(hosts, (h) => {
    const scores = [h.label, h.folder.join("/"), h.hostname]
      .map((t) => fuzzy(q, t))
      .filter((s): s is number => s !== null);
    return scores.length ? Math.max(...scores) : null;
  }).map((h): Item => ({
    id: `host:${h.id}`,
    section: "Hosts",
    label: `Connect: ${[...h.folder, h.label].join("/")}`,
    run: () => void useSessions.getState().open({ hostId: h.id }, h.label),
  }));
  const actions = rank(listCommands(), (c) => fuzzy(q, `${c.title} ${c.keywords.join(" ")}`)).map((c): Item => ({
    id: `cmd:${c.id}`,
    section: "Actions",
    label: c.title,
    shortcut: c.shortcut,
    run: c.run,
  }));
  const items = [...hostItems.slice(0, 40), ...actions];
  if (
    q &&
    ((q.includes("@") && isQuick(q)) || (!hostItems.length && (isBareHost(q) || (/^\w+$/.test(q) && !actions.length))))
  ) {
    items.unshift({
      id: "quick",
      section: "Quick connect",
      label: `Quick connect to ${q}`,
      run: () => void useSessions.getState().open({ quick: q }),
    });
  }
  return items.slice(0, CAP);
}

export function CommandPalette({ onClose }: { onClose: () => void }) {
  const hosts = useHosts((s) => s.hosts);
  const [query, setQuery] = useState("");
  const [at, setAt] = useState(0);
  // Read before the input's autoFocus; Base UI would otherwise treat the input as the element to return to.
  const opener = useRef(document.activeElement instanceof HTMLElement ? document.activeElement : null);
  const restore = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  // StrictMode's simulated unmount schedules a restore; the remount cancels it, so only a real close restores.
  useEffect(() => clearTimeout(restore.current), []);
  const items = useMemo(() => buildItems(query.trim(), hosts), [query, hosts]);
  const cur = Math.min(at, items.length - 1);
  useEffect(() => {
    document.getElementById(`pal-${items[cur]?.id}`)?.scrollIntoView?.({ block: "nearest" });
  }, [cur, items]);

  function run(i: Item | undefined) {
    if (!i) return;
    onClose();
    void i.run();
  }
  function onKey(e: KeyboardEvent) {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      setAt((cur + (e.key === "ArrowDown" ? 1 : -1) + items.length) % Math.max(items.length, 1));
    } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
      e.preventDefault();
      run(items[cur]);
    }
  }

  return (
    <Dialog.Root open modal={DIALOG_MODAL} onOpenChange={(o) => !o && onClose()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="dlg-overlay" />
        <Dialog.Popup
          className="palette"
          // A command may have opened a dialog or focused a terminal: once the palette is gone, restore the opener
          // only if focus fell to body. Base UI asks for the target before removal, so the check is deferred.
          finalFocus={() => {
            clearTimeout(restore.current);
            restore.current = setTimeout(() => {
              if (opener.current?.isConnected && document.activeElement === document.body) opener.current.focus();
            });
            return false;
          }}
        >
          <Dialog.Title className="sr">Command palette</Dialog.Title>
          <input
            role="combobox"
            aria-expanded="true"
            aria-controls="palette-list"
            aria-autocomplete="list"
            aria-label="Search hosts and actions or enter user@host"
            aria-activedescendant={items[cur] ? `pal-${items[cur].id}` : undefined}
            placeholder="Search hosts and actions, or type user@host:port"
            value={query}
            autoFocus
            onChange={(e) => {
              setQuery(e.target.value);
              setAt(0);
            }}
            onKeyDown={onKey}
          />
          <div id="palette-list" role="listbox" aria-label="Results">
            {(["Quick connect", "Hosts", "Actions"] as const).map((sec) => {
              const rows = items.map((it, i) => ({ it, i })).filter((r) => r.it.section === sec);
              return (
                rows.length > 0 && (
                  <div key={sec} role="group" aria-labelledby={`pal-h-${sec}`}>
                    <div className="pal-head" id={`pal-h-${sec}`} role="presentation">
                      {sec}
                    </div>
                    {rows.map(({ it, i }) => (
                      // oxlint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/interactive-supports-focus -- combobox pattern: focus stays in the input, which drives the options via aria-activedescendant
                      <div
                        key={it.id}
                        role="option"
                        id={`pal-${it.id}`}
                        aria-selected={i === cur}
                        className="pal-item"
                        onMouseMove={() => setAt(i)}
                        onClick={() => run(it)}
                      >
                        <span>{it.label}</span>
                        {it.shortcut && <kbd>{it.shortcut}</kbd>}
                      </div>
                    ))}
                  </div>
                )
              );
            })}
            {!items.length && <p className="pal-empty">No matches</p>}
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
