import { Dialog } from "@base-ui/react/dialog";
import { useEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import { useReducedMotion } from "../../theme/reducedMotion";
import { placePalette } from "./place";
import { useHosts } from "../../state/hosts";
import { hasTab, useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { splitPane } from "../panes/panes";
import { useSnippets } from "../../state/snippets";
import { activeBackendId, runInActive } from "../snippets/run";
import { browseFiles } from "../files/register";
import { listCommands } from "./commands";
import { fuzzy } from "./fuzzy";
import { isQuick } from "./quick";
import { DIALOG_MODAL } from "../prompts/dialog";
import "./palette.css";

type Item = {
  id: string;
  section: "Quick connect" | "Hosts" | "Actions";
  label: string;
  shortcut?: string;
  disabled?: boolean;
  /** Why it cannot run now. */
  note?: string;
  run: () => void | Promise<unknown>;
};

const isBareHost = (q: string) => q === "localhost" || (/^[A-Za-z0-9.-]+$/.test(q) && /[.-]/.test(q));
const CAP = 50;

/** Matching items with their scores, best first. */
const rank = <T,>(xs: T[], score: (x: T) => number | null) =>
  xs
    .flatMap((x) => {
      const s = score(x);
      return s === null ? [] : [{ x, s }];
    })
    .sort((a, b) => b.s - a.s);
type Scored = { s: number; it: Item };
const SECTIONS = ["Quick connect", "Hosts", "Actions"] as const;
/** An empty query lists at most this many hosts, so actions and snippets stay in the capped list. */
const EMPTY_HOSTS = 30;
/** ...and at most this many snippets, reserved room in the list. */
const EMPTY_SNIPPETS = 10;
/** A query offers "Browse files" for this many of its best host matches. */
const BROWSE_HOSTS = 5;

export function buildItems(
  q: string,
  hosts: ReturnType<typeof useHosts.getState>["hosts"],
  snippets: ReturnType<typeof useSnippets.getState>["snippets"] = [],
): Item[] {
  const { active } = useUi.getState();
  const terminalTab = hasTab(useSessions.getState().sessions, active) ? active : null;
  const hostItems = rank(hosts, (h) => {
    const scores = [h.label, h.folder.join("/"), h.hostname]
      .map((t) => fuzzy(q, t))
      .filter((s): s is number => s !== null);
    return scores.length ? Math.max(...scores) : null;
  }).flatMap(({ x: h, s }, i): Scored[] => {
    const name = [...h.folder, h.label].join("/");
    const connect: Scored = {
      s,
      it: {
        id: `host:${h.id}`,
        section: "Hosts",
        label: `Connect: ${name}`,
        run: () => void useSessions.getState().open({ hostId: h.id }, h.label),
      },
    };
    // Only for a query's best few hosts: the list keeps room for the other hosts and actions.
    const files: Scored = {
      s,
      it: {
        id: `files:${h.id}`,
        section: "Hosts",
        label: `Browse files: ${name}`,
        run: () => browseFiles(h.id, h.label),
      },
    };
    return q && i < BROWSE_HOSTS ? [connect, files] : [connect];
  });
  // "Split with host…": a new pane on a host beside the active terminal tab's focused pane. Scored on its own label,
  // so "split" finds it; like Browse files, only for a query's best few hosts.
  const splitLabel = (h: (typeof hosts)[number]) => `Split with host: ${[...h.folder, h.label].join("/")}`;
  const splitItems: Scored[] =
    terminalTab && q
      ? rank(hosts, (h) => fuzzy(q, splitLabel(h)))
          .slice(0, BROWSE_HOSTS)
          .map(({ x: h, s }) => ({
            s,
            it: {
              id: `split:${h.id}`,
              section: "Hosts",
              label: splitLabel(h),
              run: () => void splitPane(terminalTab, "row", { hostId: h.id }, h.label),
            },
          }))
      : [];
  const actions = rank(listCommands(), (c) => fuzzy(q, `${c.title} ${c.keywords.join(" ")}`)).map(
    ({ x: c, s }): Scored => ({
      s,
      it: {
        id: `cmd:${c.id}`,
        section: "Actions",
        label: c.title,
        shortcut: c.shortcut,
        disabled: c.disabled?.(),
        note: c.note?.(),
        run: c.run,
      },
    }),
  );
  const noTerminal = activeBackendId() === null;
  const snippetItems = rank(snippets, (s) => fuzzy(q, `Run snippet: ${s.label}`)).map(({ x: s, s: score }): Scored => ({
    s: score,
    it: {
      id: `snippet:${s.id}`,
      section: "Actions",
      label: `Run snippet: ${s.label}`,
      disabled: noTerminal,
      note: noTerminal ? "Open a connected terminal first" : undefined,
      run: () => runInActive(s),
    },
  }));
  // With a query every result competes by score; with none, hosts are limited and snippets keep their room.
  const room = Math.max(0, CAP - Math.min(snippetItems.length, EMPTY_SNIPPETS));
  const picked = q
    ? [...hostItems, ...splitItems, ...actions, ...snippetItems].sort((a, b) => b.s - a.s)
    : [...hostItems.slice(0, EMPTY_HOSTS), ...actions].slice(0, room).concat(snippetItems.slice(0, EMPTY_SNIPPETS));
  const items: Item[] = picked.map((r) => r.it);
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
  return items.slice(0, CAP).sort((a, b) => SECTIONS.indexOf(a.section) - SECTIONS.indexOf(b.section));
}

/**
 * The command palette. It stays mounted closed so Base UI can play its close: it grows out of the title-bar pill and
 * shrinks back into it (motion in palette.css). Each opening starts afresh (the popup's state unmounts with it).
 */
export function CommandPalette({ open = true, onClose }: { open?: boolean; onClose: () => void }) {
  return (
    <Dialog.Root open={open} modal={DIALOG_MODAL} onOpenChange={(o) => !o && onClose()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="dlg-overlay pal-overlay" />
        <PalettePopup open={open} onClose={onClose} />
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** The pill's rect and the window width, read as the palette opens and when the window resizes. */
const measure = () => ({
  pill: document.querySelector(".cmd-pill")?.getBoundingClientRect() ?? null,
  windowWidth: window.innerWidth,
});

/** Where the palette rests and grows from, as inline style (null style: the stylesheet's place, no growth). */
function usePlacement() {
  const reduced = useReducedMotion();
  const [at, setAt] = useState(measure);
  useEffect(() => {
    const onResize = () => setAt(measure());
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);
  const place = placePalette(at.pill, at.windowWidth, reduced);
  if (!place) return undefined;
  const { left, top, width, grow } = place;
  return {
    left,
    top,
    width,
    ...(grow && {
      "--pal-dx": `${grow.dx}px`,
      "--pal-dy": `${grow.dy}px`,
      "--pal-pw": `${grow.w}px`,
      "--pal-ph": `${grow.h}px`,
    }),
  } as CSSProperties; // custom properties are not in CSSProperties' keys
}

function PalettePopup({ open, onClose }: { open: boolean; onClose: () => void }) {
  const style = usePlacement();
  const hosts = useHosts((s) => s.hosts);
  const snippets = useSnippets((s) => s.snippets);
  const refreshSnippets = useSnippets((s) => s.refresh);
  useEffect(() => void refreshSnippets(), [refreshSnippets]);
  const [query, setQuery] = useState("");
  const [at, setAt] = useState(0);
  // Read before the input's autoFocus; Base UI would otherwise treat the input as the element to return to.
  const opener = useRef(document.activeElement instanceof HTMLElement ? document.activeElement : null);
  const restore = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  // StrictMode's simulated unmount schedules a restore; the remount cancels it, so only a real close restores.
  useEffect(() => clearTimeout(restore.current), []);
  const items = useMemo(() => buildItems(query.trim(), hosts, snippets), [query, hosts, snippets]);
  const cur = Math.min(at, items.length - 1);
  useEffect(() => {
    document.getElementById(`pal-${items[cur]?.id}`)?.scrollIntoView?.({ block: "nearest" });
  }, [cur, items]);

  function run(i: Item | undefined) {
    // Closing (it shrinks back into the pill): a second click or Enter must not run anything again.
    if (!open || !i || i.disabled) return;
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
    <Dialog.Popup
      className="palette"
      style={style}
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
                    aria-disabled={it.disabled || undefined}
                    className="pal-item"
                    onMouseMove={() => setAt(i)}
                    onClick={() => run(it)}
                  >
                    <span>{it.label}</span>
                    {it.note && <span className="dim">{it.note}</span>}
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
  );
}
