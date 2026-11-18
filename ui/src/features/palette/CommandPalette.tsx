import * as Dialog from "@radix-ui/react-dialog";
import { useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { listCommands } from "./commands";
import { fuzzy } from "./fuzzy";
import "./palette.css";

type Item = { id: string; section: "Quick connect" | "Hosts" | "Actions"; label: string; shortcut?: string; run: () => void | Promise<unknown> };

const USER_HOST = /^[^\s@]+@[^\s:]+(:\d+)?$/;
const isBareHost = (q: string) => q === "localhost" || (/^[A-Za-z0-9.-]+$/.test(q) && /[.-]/.test(q));
const CAP = 50;

const rank = <T,>(xs: T[], score: (x: T) => number | null) =>
  xs.flatMap((x) => { const s = score(x); return s === null ? [] : [{ x, s }]; }).sort((a, b) => b.s - a.s).map((r) => r.x);

export function buildItems(q: string, hosts: ReturnType<typeof useHosts.getState>["hosts"]): Item[] {
  const hostItems = rank(hosts, (h) => {
    const scores = [h.label, h.folder.join("/"), h.hostname].map((t) => fuzzy(q, t)).filter((s): s is number => s !== null);
    return scores.length ? Math.max(...scores) : null;
  }).map((h): Item => ({
    id: `host:${h.id}`, section: "Hosts", label: `Connect: ${[...h.folder, h.label].join("/")}`,
    run: () => void useSessions.getState().open({ hostId: h.id }, h.label),
  }));
  const actions = rank(listCommands(), (c) => fuzzy(q, `${c.title} ${c.keywords.join(" ")}`)).map((c): Item => ({ id: `cmd:${c.id}`, section: "Actions", label: c.title, shortcut: c.shortcut, run: c.run }));
  const items = [...hostItems.slice(0, 40), ...actions];
  if (q && (USER_HOST.test(q) || (!hostItems.length && (isBareHost(q) || (/^\w+$/.test(q) && !actions.length))))) {
    items.unshift({ id: "quick", section: "Quick connect", label: `Quick connect to ${q}`, run: () => void useSessions.getState().open({ quick: q }) });
  }
  return items.slice(0, CAP);
}

export function CommandPalette({ onClose }: { onClose: () => void }) {
  const hosts = useHosts((s) => s.hosts);
  const [query, setQuery] = useState("");
  const [at, setAt] = useState(0);
  // Radix only restores focus to a Trigger; the palette has none, so remember the opener.
  const opener = useRef(document.activeElement as HTMLElement | null);
  const items = useMemo(() => buildItems(query.trim(), hosts), [query, hosts]);
  const cur = Math.min(at, items.length - 1);

  function run(i: Item | undefined) {
    if (!i) return;
    onClose();
    void i.run();
  }
  function onKey(e: KeyboardEvent) {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      setAt((cur + (e.key === "ArrowDown" ? 1 : -1) + items.length) % Math.max(items.length, 1));
    } else if (e.key === "Enter") { e.preventDefault(); run(items[cur]); }
  }

  return (
    <Dialog.Root open onOpenChange={(o) => !o && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="dlg-overlay" />
        <Dialog.Content className="palette" aria-describedby={undefined}
          // A command may have opened a dialog; only restore when focus fell to body.
          onCloseAutoFocus={(e) => { e.preventDefault(); if (opener.current?.isConnected && document.activeElement === document.body) opener.current.focus(); }}>
          <Dialog.Title className="sr">Command palette</Dialog.Title>
          <input role="combobox" aria-expanded="true" aria-controls="palette-list" aria-autocomplete="list" aria-label="Search hosts and actions or enter user@host"
            aria-activedescendant={items[cur] ? `pal-${items[cur].id}` : undefined} placeholder="Search hosts and actions, or type user@host:port"
            value={query} autoFocus onChange={(e) => { setQuery(e.target.value); setAt(0); }} onKeyDown={onKey} />
          <div id="palette-list" role="listbox" aria-label="Results">
            {items.map((it, i) => (
              <div key={it.id} role="presentation">
                {(i === 0 || items[i - 1].section !== it.section) && <div className="pal-head" role="presentation">{it.section}</div>}
                <div role="option" id={`pal-${it.id}`} aria-selected={i === cur} className="pal-item" onMouseMove={() => setAt(i)} onClick={() => run(it)}>
                  <span>{it.label}</span>{it.shortcut && <kbd>{it.shortcut}</kbd>}
                </div>
              </div>
            ))}
            {!items.length && <p className="pal-empty">No matches</p>}
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
