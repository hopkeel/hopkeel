import { useEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type MutableRefObject } from "react";
import type { RemoteEntryDto } from "../../bindings";
import { bytes } from "../tunnels/store";
import { RowMenu, downloadable, type RowAction } from "./RowMenu";
import { remoteText } from "../../app/remoteText";
import { useItemMenu } from "../../app/ItemMenu";
import { viaBackdrop } from "../../app/menus";

const isDir = (e: RemoteEntryDto) => e.kind.type === "Dir";
/** Dirs first, then by name; dotfiles only with Show hidden; the filter matches names, ignoring case. */
export const shown = (list: readonly RemoteEntryDto[], hidden: boolean, filter: string) => {
  const f = filter.trim().toLowerCase();
  return list
    .filter((e) => (hidden || !e.name.startsWith(".")) && (!f || e.name.toLowerCase().includes(f)))
    .sort((a, b) => Number(isDir(b)) - Number(isDir(a)) || a.name.localeCompare(b.name, undefined, { numeric: true }));
};

const DAY = 86_400_000;
const hm = (d: Date) => `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
/** As on the board: "Today 09:41", "Sat 16:02" within the week, else "Oct 30" (with the year when not this one). */
export function modified(mtime: number | null, now = Date.now()) {
  if (mtime === null) return "—";
  const d = new Date(mtime * 1000);
  const start = new Date(now).setHours(0, 0, 0, 0);
  if (d.getTime() >= start) return `Today ${hm(d)}`;
  if (d.getTime() >= start - 6 * DAY) return `${d.toLocaleDateString("en-US", { weekday: "short" })} ${hm(d)}`;
  const md = d.toLocaleDateString("en-US", { month: "short", day: "numeric" });
  return d.getFullYear() === new Date(now).getFullYear() ? md : `${md} ${d.getFullYear()}`;
}
const size = (e: RemoteEntryDto) =>
  e.kind.type === "Symlink" ? `→ ${e.kind.data.target ?? "?"}` : isDir(e) ? "—" : bytes(e.size);

type Props = {
  entries: RemoteEntryDto[];
  /** Whether focus was last in the list (owned by the view: the list remounts per folder). */
  focusRef: MutableRefObject<boolean>;
  onOpen: (e: RemoteEntryDto) => void;
  onUp: () => void;
  onAction: (a: RowAction, targets: RemoteEntryDto[]) => void;
};

/** The folder's rows (an APG grid): ↑/↓, Home/End, Enter, Backspace, F2, Delete and Ctrl+A act on the focused row or selection. */
export function FileList({ entries, focusRef, onOpen, onUp, onAction }: Props) {
  const [sel, setSel] = useState<ReadonlySet<string>>(new Set());
  const [focus, setFocus] = useState(0);
  const rows = useRef<(HTMLElement | null)[]>([]);
  const grid = useRef<HTMLDivElement>(null);
  // One item list per row renders its ⋯ menu and its context menu (A-09).
  const menu = useItemMenu();
  const at = Math.min(focus, Math.max(0, entries.length - 1));
  // Navigating remounts the list and a delete removes the focused row: either drops focus to the page. If the list had
  // it, take it back (the row at the same place, else the grid) so the keys keep working; never on a hidden tab.
  useEffect(() => {
    const a = document.activeElement;
    if (!focusRef.current || (a && a !== document.body) || grid.current?.closest("[hidden]")) return;
    ((entries.length ? rows.current[at] : null) ?? grid.current)?.focus();
  }, [entries, at, focusRef]);
  const picked = (e: RemoteEntryDto) => (sel.has(e.path) ? entries.filter((x) => sel.has(x.path)) : [e]);
  const move = (i: number) => {
    setFocus(i);
    rows.current[i]?.focus();
  };
  function onKey(ev: KeyboardEvent) {
    // Only a row itself: not its ⋯ menu, which bubbles here through React's tree.
    const i = ev.target instanceof HTMLElement ? rows.current.indexOf(ev.target) : -1;
    // The grid itself holds focus in an empty folder: Backspace still goes up.
    if (i < 0 && ev.target === grid.current && ev.key === "Backspace") return onUp();
    if (i < 0) return;
    const cur = entries[i];
    const k = ev.key;
    if (k === "Home" || k === "End") move(k === "Home" ? 0 : entries.length - 1);
    else if (k === "ArrowDown" || k === "ArrowUp")
      move(Math.max(0, Math.min(entries.length - 1, i + (k === "ArrowDown" ? 1 : -1))));
    else if (k === "Backspace") onUp();
    else if ((ev.ctrlKey || ev.metaKey) && k.toLowerCase() === "a") setSel(new Set(entries.map((e) => e.path)));
    else if (!cur) return;
    else if (menu.onKey(cur.path, ev)) return;
    else if (k === "Enter") onOpen(cur);
    else if (k === "F2") onAction("rename", [cur]);
    else if (k === "Delete") onAction("delete", picked(cur));
    else return;
    ev.preventDefault();
  }
  function onClick(ev: MouseEvent, i: number, e: RemoteEntryDto) {
    setFocus(i);
    const next = new Set(ev.ctrlKey || ev.metaKey ? sel : []);
    if (next.has(e.path)) next.delete(e.path);
    else next.add(e.path);
    setSel(next);
  }
  return (
    // oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- APG grid: key handling for the focused row lives on the grid
    <div
      ref={grid}
      role="grid"
      aria-label="Files"
      aria-multiselectable="true"
      tabIndex={-1}
      className="fv-grid"
      onKeyDown={onKey}
      onFocus={() => void (focusRef.current = true)}
      // Focus moving to another control ends it; to nowhere (the focused row went away) keeps it.
      onBlur={(e) => void (e.relatedTarget && !grid.current?.contains(e.relatedTarget) && (focusRef.current = false))}
    >
      <div role="row" className="fv-row fv-headrow">
        <span role="columnheader">NAME</span>
        <span role="columnheader">SIZE</span>
        <span role="columnheader">MODIFIED</span>
      </div>
      {entries.map((e, i) => (
        // oxlint-disable-next-line jsx-a11y/click-events-have-key-events -- APG grid: the focused row's keys are handled on the grid
        <div
          key={e.path}
          role="row"
          ref={(el) => void (rows.current[i] = el)}
          aria-label={remoteText(e.name)}
          aria-selected={sel.has(e.path)}
          tabIndex={i === at ? 0 : -1}
          className="fv-row"
          onClick={(ev) => onClick(ev, i, e)}
          onDoubleClick={() => onOpen(e)}
          onContextMenu={(ev) => {
            if (viaBackdrop(ev)) return;
            // A-09: a row outside the selection is selected alone first; inside it, the menu acts on all of it.
            if (!sel.has(e.path)) {
              setFocus(i);
              setSel(new Set([e.path]));
            }
            menu.onContextMenu(e.path)(ev);
          }}
        >
          <span role="gridcell" className="fv-name">
            <span className="fv-mark" data-dir={isDir(e) || undefined} aria-hidden="true" />
            <span className="fv-text">{remoteText(e.name)}</span>
          </span>
          <span role="gridcell" className="fv-size">
            {size(e)}
          </span>
          <span role="gridcell" className="fv-mod">
            {modified(e.mtime)}
            <RowMenu
              m={menu}
              entry={e}
              sel={picked(e)}
              onAction={(a) =>
                onAction(a, a === "delete" ? picked(e) : a === "download" ? downloadable(picked(e)) : [e])
              }
            />
          </span>
        </div>
      ))}
      {entries.length === 0 && <p className="sp-empty">Nothing here.</p>}
    </div>
  );
}
