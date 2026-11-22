import { useState, type DragEvent, type KeyboardEvent, type MouseEvent } from "react";
import { Icon } from "../../app/icons";
import { ItemMenu, useItemMenu, type MenuItem } from "../../app/ItemMenu";

/** A subfolder of the folder open in the list: its name and how many hosts it holds (all levels). */
export type SubFolder = { readonly name: string; readonly count: number };
/** The list's subfolders and what their rows do. */
export type SubFolders = {
  readonly list: readonly SubFolder[];
  readonly open: (name: string) => void;
  /** The row's ⋯ and context menu after Open: the tree's items for that folder. */
  readonly items: (name: string) => MenuItem[];
  /** Whether the host rows being dragged may land in these folders (false: none, or from another vault). */
  readonly canDrop: () => boolean;
  /** Moves the dragged host rows into subfolder `name`. */
  readonly drop: (name: string) => void;
};

/** The direct subfolders of `path`, by name, from the folders of its vault's `hosts` and the tab's empty `extras`;
 * each counts the hosts at any depth inside it. */
export function subFolders(
  hosts: readonly { folder: readonly string[] }[],
  extras: readonly (readonly string[])[],
  path: readonly string[],
): SubFolder[] {
  const count = new Map<string, number>();
  const under = (f: readonly string[]) =>
    f.length > path.length && path.every((x, i) => f[i] === x) ? f[path.length] : undefined;
  for (const f of extras) {
    const n = under(f);
    if (n !== undefined && !count.has(n)) count.set(n, 0);
  }
  for (const h of hosts) {
    const n = under(h.folder);
    if (n !== undefined) count.set(n, (count.get(n) ?? 0) + 1);
  }
  return [...count].map(([name, c]) => ({ name, count: c })).sort((a, b) => a.name.localeCompare(b.name));
}

type Props = {
  view: "list" | "grid";
  folder: SubFolder;
  folders: SubFolders;
  tabIndex: number;
  rowRef: (el: HTMLElement | null) => void;
  /** The arrow, Home and End keys: the table moves focus (a step, or an end). */
  onNavigate: (to: -1 | 1 | "first" | "last") => void;
};

const STEP = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1, Home: "first", End: "last" } as const;
const isStep = (k: string): k is keyof typeof STEP => k in STEP;

/**
 * A subfolder row above the hosts, as a file list shows folders first. Drawn like a host row with the tree's folder
 * glyph (P69); not a host, so no checkbox, drag or selection. A click or Enter opens it.
 */
export function FolderRow({ view, folder, folders, tabIndex, rowRef, onNavigate }: Props) {
  const menu = useItemMenu();
  const [over, setOver] = useState(false);
  const open = () => folders.open(folder.name);
  const items: MenuItem[] = [
    { id: "open", label: "Open", kbd: "Enter", keys: "Enter", onClick: open },
    ...folders.items(folder.name),
  ];
  const actions = <ItemMenu m={menu} items={items} label={`Actions for folder ${folder.name}`} stopClick />;
  const hosts = `${folder.count} ${folder.count === 1 ? "host" : "hosts"}`;
  const row = {
    role: "row",
    ref: rowRef,
    tabIndex,
    "aria-label": `${folder.name}, folder, ${hosts}`,
    // A grid row in a multi-select grid, but never part of a selection.
    "aria-selected": false,
    onClick: (e: MouseEvent<HTMLElement>) => {
      // React bubbles clicks from the portalled menu through here; only the row's own DOM counts.
      const t = e.target;
      if (t instanceof Element && e.currentTarget.contains(t) && !t.closest("button")) open();
    },
    onKeyDown: (e: KeyboardEvent<HTMLElement>) => {
      if (e.target !== e.currentTarget || menu.onKey("", e)) return;
      if (isStep(e.key)) {
        e.preventDefault();
        onNavigate(STEP[e.key]);
      } else if (e.key === "Enter") {
        e.preventDefault();
        open();
      }
    },
    onContextMenu: menu.onContextMenu(),
    // Host rows dragged onto it move into it, as onto the tree's folder (the hint under the list says so).
    "data-over": over,
    onDragOver: (e: DragEvent) => {
      if (!folders.canDrop()) return;
      e.preventDefault();
      setOver(true);
    },
    onDragLeave: () => setOver(false),
    onDrop: (e: DragEvent) => {
      e.preventDefault();
      setOver(false);
      folders.drop(folder.name);
    },
  };
  const name = (
    <span className="ht-name">
      <Icon name="folder" className="ti-folder" />
      <span className="ht-label" title={folder.name}>
        {folder.name}
      </span>
    </span>
  );
  return view === "list" ? (
    <tr {...row} className="ht-folder drop-target">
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
    <div {...row} className="tile ht-folder drop-target">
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
