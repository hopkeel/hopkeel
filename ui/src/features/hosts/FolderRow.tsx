import { useState, type DragEvent, type FocusEvent, type KeyboardEvent, type MouseEvent } from "react";
import { Icon } from "../../app/icons";
import { ItemMenu, useItemMenu, type MenuItem } from "../../app/ItemMenu";
import { CUT_DESC, clipKey } from "./clipboard";
import { MENU_ICON } from "../../app/menuIcons";

/** A subfolder of the folder open in the list: how many hosts sit anywhere below it, and whether any sit deeper
 * than the subfolder itself. */
export type SubFolder = { readonly name: string; readonly count: number; readonly deep: boolean };
/** The list's subfolders and what their rows do. */
export type SubFolders = {
  readonly list: readonly SubFolder[];
  readonly open: (name: string) => void;
  /** The row's ⋯ and context menu after Open: the tree's items for that folder. Its Del and cut/copy/paste keys work
   * on the row too. */
  readonly items: (name: string) => MenuItem[];
  /** Whether subfolder `name` is marked by a cut. */
  readonly isCut: (name: string) => boolean;
  /** Esc on a row: forgets what is marked (absent while nothing is). */
  readonly clearCut?: () => void;
  /** Moves the dragged host rows into subfolder `name`; absent where folders take no drops (a team vault). */
  readonly drop?: (name: string) => Promise<void>;
  /** Whether the host rows being dragged now may land here (the tree's rule, `hostsMayLand`). */
  readonly dropOk: boolean;
};

/** The direct subfolders of `path`, by name, from the folders of its vault's `hosts` and the tab's empty `extras`. */
export function subFolders(
  hosts: readonly { folder: readonly string[] }[],
  extras: readonly (readonly string[])[],
  path: readonly string[],
): SubFolder[] {
  const subs = new Map<string, { count: number; deep: boolean }>();
  const under = (f: readonly string[]) =>
    f.length > path.length && path.every((x, i) => f[i] === x) ? f[path.length] : undefined;
  for (const f of extras) {
    const n = under(f);
    if (n !== undefined && !subs.has(n)) subs.set(n, { count: 0, deep: false });
  }
  for (const h of hosts) {
    const n = under(h.folder);
    if (n === undefined) continue;
    const s = subs.get(n) ?? { count: 0, deep: false };
    subs.set(n, { count: s.count + 1, deep: s.deep || h.folder.length > path.length + 1 });
  }
  return [...subs].map(([name, s]) => ({ name, ...s })).sort((a, b) => a.name.localeCompare(b.name));
}

/** "2 hosts" when they all sit directly in the folder, "2 hosts inside" when some are deeper. */
export const hostCount = (f: SubFolder) => `${f.count} ${f.count === 1 ? "host" : "hosts"}${f.deep ? " inside" : ""}`;

type Props = {
  view: "list" | "grid";
  folder: SubFolder;
  folders: SubFolders;
  tabIndex: number;
  rowRef: (el: HTMLElement | null) => void;
  /** The arrow, Home and End keys: the table moves focus (a step, or an end). */
  onNavigate: (to: -1 | 1 | "first" | "last") => void;
  /** The row took focus or a right-click: it becomes the row the arrows move from. */
  onCurrent: () => void;
};

const STEP = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1, Home: "first", End: "last" } as const;
const isStep = (k: string): k is keyof typeof STEP => k in STEP;

/**
 * A subfolder row above the hosts, as a file manager shows folders first. Drawn like a host row with the tree's folder
 * glyph (P69); not a host, so no checkbox, drag or selection. A click or Enter opens it.
 */
export function FolderRow({ view, folder, folders, tabIndex, rowRef, onNavigate, onCurrent }: Props) {
  const menu = useItemMenu();
  const [over, setOver] = useState(false);
  const open = () => folders.open(folder.name);
  // Acting on the row (from its ⋯ too) makes it the list's tab stop, so a dialog that closes can hand focus back to it.
  const items: MenuItem[] = [
    { id: "open", label: "Open", icon: MENU_ICON.open, kbd: "Enter", keys: "Enter", onClick: open },
    ...folders.items(folder.name),
  ].map((it) => ({ ...it, onClick: () => (onCurrent(), it.onClick()) }));
  const actions = <ItemMenu m={menu} items={items} label={`Actions for folder ${folder.name}`} stopClick />;
  const hosts = hostCount(folder);
  const cut = folders.isCut(folder.name);
  const { drop } = folders;
  const row = {
    role: "row",
    ref: rowRef,
    tabIndex,
    "aria-label": `${folder.name}, folder, ${hosts}`,
    "data-folder": folder.name,
    // A grid row in a multi-select grid, but never part of a selection.
    "aria-selected": false,
    "data-cut": cut || undefined,
    "aria-description": cut ? CUT_DESC : undefined,
    onClick: (e: MouseEvent<HTMLElement>) => {
      // React bubbles clicks from the portalled menu through here; only the row's own DOM counts.
      const t = e.target;
      if (t instanceof Element && e.currentTarget.contains(t) && !t.closest("button")) open();
    },
    onFocus: (e: FocusEvent<HTMLElement>) => e.target === e.currentTarget && onCurrent(),
    onKeyDown: (e: KeyboardEvent<HTMLElement>) => {
      if (e.target !== e.currentTarget || menu.onKey("", e)) return;
      // The menu's shortcuts, from its own items (A-09: one list): Del, and cut / copy / paste.
      const ck = clipKey(e);
      const it = items.find((i) => i.id === (e.key === "Delete" ? "delete" : ck ? `clip-${ck}` : null));
      if (isStep(e.key)) {
        e.preventDefault();
        onNavigate(STEP[e.key]);
      } else if (e.key === "Enter") {
        e.preventDefault();
        open();
      } else if (it) {
        e.preventDefault();
        it.onClick();
      } else if (e.key === "Escape" && folders.clearCut && menu.openFor === null) {
        e.preventDefault();
        folders.clearCut();
      }
    },
    onContextMenu: (e: MouseEvent<HTMLElement>) => {
      onCurrent();
      menu.onContextMenu()(e);
    },
    // Host rows dragged onto it move into it, by the tree's rule (the hint under the list says so).
    ...(drop && {
      "data-over": over,
      onDragOver: (e: DragEvent) => {
        if (!folders.dropOk) return;
        e.preventDefault();
        setOver(true);
      },
      onDragLeave: () => setOver(false),
      onDrop: (e: DragEvent) => {
        e.preventDefault();
        setOver(false);
        if (folders.dropOk) void drop(folder.name);
      },
    }),
  };
  const cls = `ht-folder${drop ? " drop-target" : ""}`;
  const name = (
    <span className="ht-name">
      <Icon name="folder" className="ti-folder" />
      <span className="ht-label" title={folder.name}>
        {folder.name}
      </span>
    </span>
  );
  return view === "list" ? (
    <tr {...row} className={cls}>
      <td>
        <span className="sr">Folder</span>
      </td>
      <td>{name}</td>
      <td className="dim">{hosts}</td>
      <td>
        <span className="sr">No OS</span>
      </td>
      <td>
        <span className="sr">No tags</span>
      </td>
      <td className="ht-act">{actions}</td>
    </tr>
  ) : (
    <div {...row} className={`tile ${cls}`}>
      <div role="gridcell" className="tile-top">
        {/* Where a host tile has its checkbox, so the glyphs line up. */}
        <span className="tile-nocheck" aria-hidden="true" />
        {name}
        {actions}
      </div>
      <div role="gridcell" className="dim">
        {hosts}
      </div>
    </div>
  );
}
