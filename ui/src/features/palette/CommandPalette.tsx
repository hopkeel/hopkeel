import { openConnection } from "../remote/RemoteFolder";
import { useRemote } from "../remote/store";
import { isPool } from "../remote/words";
import { Dialog } from "@base-ui/react/dialog";
import { useEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import { useReducedMotion } from "../../theme/reducedMotion";
import { placePalette } from "./place";
import { inVault, teamIds, useHosts } from "../../state/hosts";
import { hasTab, useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { splitPane, splitRefusal } from "../panes/panes";
import { useSnippets } from "../../state/snippets";
import { activeBackendId, runInActive } from "../snippets/run";
import { browseFiles } from "../files/register";
import { listCommands } from "./commands";
import { fuzzy } from "./fuzzy";
import { isQuick } from "./quick";
import { DIALOG_MODAL } from "../prompts/dialog";
import { showVault } from "../vaults/store";
import "./palette.css";

type Item = {
  id: string;
  section: "Quick connect" | "Hosts" | "Vaults" | "Members" | "Devices and recovery" | "Actions" | "Other vaults";
  label: string;
  shortcut?: string;
  disabled?: boolean;
  /** Why it cannot run now, or where it opens. */
  note?: string;
  /** Runs without closing the palette (the "Also in other vaults" line). */
  keep?: boolean;
  /** The vault an "Other vaults" match is in: its id (the group), and its name (the heading). */
  group?: string;
  groupName?: string;
  /** The "Also in other vaults" line: whether its matches show. */
  expanded?: boolean;
  run: () => void | Promise<unknown>;
};

/** One vault in view (owner R2 G): hosts outside it collapse into one line, expanded under their vaults' names. */
export type VaultScope = {
  inView: (h: { vault_id: string }) => boolean;
  vaultName: (id: string) => string;
  /** The other vaults' matches are shown. */
  expanded: boolean;
  onMore: () => void;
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
// The F13 groups come after Actions, so "settings" still runs Settings; Members leads them ("invite" is an invite).
const SECTIONS = [
  "Quick connect",
  "Hosts",
  "Actions",
  "Members",
  "Vaults",
  "Devices and recovery",
  "Other vaults",
] as const;
/** An empty query lists at most this many hosts, so actions and snippets stay in the capped list. */
const EMPTY_HOSTS = 30;
/** ...and at most this many snippets, reserved room in the list. */
const EMPTY_SNIPPETS = 10;
/** A query offers "Browse files" for this many of its best host matches. */
const BROWSE_HOSTS = 5;

export function buildItems(
  q: string,
  allHosts: ReturnType<typeof useHosts.getState>["hosts"],
  snippets: ReturnType<typeof useSnippets.getState>["snippets"] = [],
  scope?: VaultScope,
): Item[] {
  const hosts = scope ? allHosts.filter(scope.inView) : allHosts;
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
  const full = terminalTab ? splitRefusal(terminalTab) : null;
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
              ...(full ? { disabled: true, note: full } : {}),
              run: () => void splitPane(terminalTab, "row", { hostId: h.id }, h.label),
            },
          }))
      : [];
  // Remote desktop connections of the signed-in servers (M3b G4): found by their plain name, only with a query.
  const remote = useRemote.getState();
  const remoteItems: Scored[] = q
    ? rank(
        remote.servers.flatMap((sv) => {
          const c = remote.conns[sv.id];
          // A pool has no connection id to open (G8).
          return c?.status === "loaded" ? c.list.filter((x) => !isPool(x)).map((x) => ({ sv: sv.id, x })) : [];
        }),
        ({ x }) => fuzzy(q, x.name),
      ).map(({ x: { sv, x }, s }) => ({
        s,
        it: {
          id: `remote:${sv}:${x.data_source}:${x.id}`,
          section: "Hosts",
          label: `Remote desktop: ${x.name}`,
          run: () => openConnection(sv, x),
        },
      }))
    : [];
  const actions = rank(listCommands(), (c) => fuzzy(q, `${c.title} ${c.keywords.join(" ")}`)).map(
    ({ x: c, s }): Scored => ({
      s,
      it: {
        id: `cmd:${c.id}`,
        section: c.group ?? "Actions",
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
    ? [...hostItems, ...remoteItems, ...splitItems, ...actions, ...snippetItems].sort((a, b) => b.s - a.s)
    : // With no query the grouped commands (one set per team vault) wait to be typed for; the plain actions show.
      [...hostItems.slice(0, EMPTY_HOSTS), ...actions.filter(({ it }) => it.section === "Actions")]
        .slice(0, room)
        .concat(snippetItems.slice(0, EMPTY_SNIPPETS));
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
  const sorted = items.slice(0, CAP).sort((a, b) => SECTIONS.indexOf(a.section) - SECTIONS.indexOf(b.section));
  return scope && q ? sorted.concat(otherVaults(q, allHosts, scope)) : sorted;
}

/** The other vaults' host matches for `q`: one muted line, then (expanded) each under its vault's name. Opening one
 * switches the vault in view first. */
function otherVaults(q: string, allHosts: ReturnType<typeof useHosts.getState>["hosts"], scope: VaultScope): Item[] {
  const hits = rank(
    allHosts.filter((h) => !scope.inView(h)),
    (h) => {
      const scores = [h.label, h.folder.join("/"), h.hostname]
        .map((t) => fuzzy(q, t))
        .filter((s): s is number => s !== null);
      return scores.length ? Math.max(...scores) : null;
    },
  ).map((r) => r.x);
  if (!hits.length) return [];
  // The real count; the list itself is capped like every other.
  const more: Item = {
    id: "others",
    section: "Other vaults",
    label: `Also in other vaults: ${hits.length} ${hits.length === 1 ? "match" : "matches"}`,
    keep: true,
    expanded: scope.expanded,
    run: scope.onMore,
  };
  if (!scope.expanded) return [more];
  const byVault = hits
    .slice(0, CAP)
    .sort(
      (a, b) =>
        scope.vaultName(a.vault_id).localeCompare(scope.vaultName(b.vault_id)) || a.vault_id.localeCompare(b.vault_id),
    );
  return [
    more,
    ...byVault.map((h): Item => {
      const name = scope.vaultName(h.vault_id);
      return {
        id: `other:${h.id}`,
        section: "Other vaults",
        group: h.vault_id,
        groupName: name,
        label: `Connect: ${[...h.folder, h.label].join("/")}`,
        note: `Opens in ${name}`,
        run: () => {
          showVault(h.vault_id);
          void useSessions.getState().open({ hostId: h.id }, h.label);
        },
      };
    }),
  ];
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
  const nav = useHosts((s) => s.navVault);
  const vaults = useHosts((s) => s.vaults);
  const personalName = useHosts((s) => s.vault?.name ?? "Personal");
  const [expanded, setExpanded] = useState(false);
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
  const items = useMemo(() => {
    const teams = teamIds(vaults);
    const scope: VaultScope = {
      inView: (h) => inVault(h, nav, teams),
      vaultName: (id) => vaults.find((v) => v.id === id)?.name ?? personalName,
      expanded,
      onMore: () => setExpanded((x) => !x),
    };
    return buildItems(query.trim(), hosts, snippets, scope);
  }, [query, hosts, snippets, nav, vaults, personalName, expanded]);
  const cur = Math.min(at, items.length - 1);
  useEffect(() => {
    document.getElementById(`pal-${items[cur]?.id}`)?.scrollIntoView?.({ block: "nearest" });
  }, [cur, items]);

  function run(i: Item | undefined) {
    // Closing (it shrinks back into the pill): a second click or Enter must not run anything again.
    if (!open || !i || i.disabled) return;
    if (i.keep) return void i.run();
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
        {SECTIONS.filter((sec) => sec !== "Other vaults").map((sec) => {
          const rows = items.map((it, i) => ({ it, i })).filter((r) => r.it.section === sec);
          // An id has no spaces: aria-labelledby reads a space as a list of ids.
          const head = `pal-h-${sec.replace(/ /g, "-")}`;
          return (
            rows.length > 0 && (
              <div key={sec} role="group" aria-labelledby={head}>
                <div className="pal-head" id={head} role="presentation">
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
        <OtherVaults items={items} cur={cur} onHover={setAt} onRun={run} />
        {!items.length && <p className="pal-empty">No matches</p>}
      </div>
    </Dialog.Popup>
  );
}

/** One option row of the palette. */
function Option({
  it,
  i,
  cur,
  onHover,
  onRun,
}: Readonly<{ it: Item; i: number; cur: number; onHover: (i: number) => void; onRun: (it: Item) => void }>) {
  return (
    // oxlint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/interactive-supports-focus -- combobox pattern: focus stays in the input, which drives the options via aria-activedescendant
    <div
      role="option"
      id={`pal-${it.id}`}
      aria-selected={i === cur}
      aria-disabled={it.disabled || undefined}
      className={it.keep ? "pal-item pal-more" : "pal-item"}
      onMouseMove={() => onHover(i)}
      onClick={() => onRun(it)}
    >
      <span>{it.label}</span>
      {/* An option can't carry aria-expanded: its name says whether the matches show (owner R2 F11). */}
      {it.keep && <span className="sr">{it.expanded ? ", shown below" : ", select to show"}</span>}
      {it.note && <span className="dim">{it.note}</span>}
      {it.shortcut && <kbd>{it.shortcut}</kbd>}
    </div>
  );
}

/** "Also in other vaults: N matches", then (expanded) each match under its vault's name (owner R2 G1/G2). */
function OtherVaults({
  items,
  cur,
  onHover,
  onRun,
}: Readonly<{ items: readonly Item[]; cur: number; onHover: (i: number) => void; onRun: (it: Item) => void }>) {
  const rows = items.map((it, i) => ({ it, i })).filter((r) => r.it.section === "Other vaults");
  const more = rows.find((r) => r.it.keep);
  if (!more) return null;
  // By vault id: two vaults with one name stay apart.
  const groups = [...new Set(rows.flatMap((r) => (r.it.group ? [r.it.group] : [])))];
  return (
    <>
      <Option it={more.it} i={more.i} cur={cur} onHover={onHover} onRun={onRun} />
      {groups.map((g, n) => (
        <div key={g} role="group" aria-labelledby={`pal-ov-${n}`}>
          <div className="pal-head" id={`pal-ov-${n}`} role="presentation">
            {rows.find((r) => r.it.group === g)?.it.groupName}
          </div>
          {rows
            .filter((r) => r.it.group === g)
            .map(({ it, i }) => (
              <Option key={it.id} it={it} i={i} cur={cur} onHover={onHover} onRun={onRun} />
            ))}
        </div>
      ))}
    </>
  );
}
