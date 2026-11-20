import { useRef, useState, type DragEvent, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import { viaBackdrop } from "../../app/menus";
import { ItemMenu, isMenuKey, useItemMenu } from "../../app/ItemMenu";
import { useHosts } from "../../state/hosts";
import { FOLDER_MIME } from "./HostTable";
import { moveFolderTo, moveHostsTo, within } from "./moves";
import { Icon } from "../../app/icons";
import { CUT_DESC, clipKey, type HostClipboard } from "./clipboard";
import { FolderNameInput, treeItems, type FolderActions } from "./TreeMenu";

export type Sel =
  { kind: "recent" } | { kind: "connected" } | { kind: "view"; id: string } | { kind: "folder"; path: string[] };
export const selKey = (s: Sel) =>
  s.kind === "folder" ? `folder:${s.path.join("/")}` : s.kind === "view" ? `view:${s.id}` : s.kind;

type Node = { name: string; path: string[]; children: Node[] };
function buildTree(paths: string[][]): Node[] {
  const root: Node = { name: "", path: [], children: [] };
  for (const p of paths) {
    let n = root;
    p.forEach((seg, i) => {
      let c = n.children.find((x) => x.name === seg);
      if (!c) n.children.push((c = { name: seg, path: p.slice(0, i + 1), children: [] }));
      n = c;
    });
  }
  const sort = (ns: Node[]) => {
    ns.sort((a, b) => a.name.localeCompare(b.name));
    ns.forEach((x) => sort(x.children));
  };
  sort(root.children);
  return root.children;
}

/** The folder path a drag carries, or null when the payload is not a list of names. */
function folderPayload(raw: string): string[] | null {
  try {
    const p: unknown = JSON.parse(raw);
    return Array.isArray(p) && p.length > 0 && p.every((x) => typeof x === "string") ? p : null;
  } catch {
    return null;
  }
}

/** Moves the dragged host rows into `target`. */
export async function dropOn(target: string[]) {
  const { dragging } = useHosts.getState();
  useHosts.setState({ dragging: [] });
  return dragging.length ? moveHostsTo(dragging, target) : null;
}

type Props = {
  sel: Sel;
  onSelect: (s: Sel) => void;
  connectedCount: number;
  extraFolders: string[][];
  onNewView: () => void;
  onOpenKeychain: () => void;
  /** Non-blocking notice after a drop, e.g. which hosts failed to move. */
  onError: (e: string | null) => void;
  /** After a folder moved, so the caller can follow it. */
  onFolderMoved?: (from: string[], to: string[]) => void;
  /** Cut / Copy / Paste of folders (menu and Cmd/Ctrl+X/C/V). */
  clip?: HostClipboard;
  /** The folder menu's actions (and F2, Del on a folder); without them the tree has no menu. */
  actions?: Omit<FolderActions, "onRename"> & {
    /** Resolves null on success, else the error to show in the name field. */
    onRename: (path: string[], name: string) => Promise<string | null>;
  };
};

export function FolderTree({
  sel,
  onSelect,
  connectedCount,
  extraFolders,
  onNewView,
  onOpenKeychain,
  onError,
  onFolderMoved,
  clip,
  actions,
}: Props) {
  const hosts = useHosts((s) => s.hosts);
  const views = useHosts((s) => s.views);
  const vault = useHosts((s) => s.vault);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [over, setOver] = useState<string | null>(null);
  // Not readable during dragover (the payload is protected then), so kept here.
  const [dragFolder, setDragFolder] = useState<string[] | null>(null);
  const tree = useRef<HTMLUListElement>(null);
  // One menu for the tree: the folder it opened on (`[]`: All hosts or the blank area).
  const menu = useItemMenu();
  const [menuPath, setMenuPath] = useState<string[]>([]);
  // The folder being renamed in place, and the one to focus once its renamed item shows.
  const [renaming, setRenaming] = useState<string | null>(null);
  const [focusKey, setFocusKey] = useState<string | null>(null);
  const renamedTo = useRef<string | null>(null);
  // Focus goes back to the renamed folder once its item (under the new path) is in the tree.
  const refocus = (k: string) =>
    k === focusKey
      ? (el: HTMLElement | null) => {
          if (!el) return;
          el.focus();
          setFocusKey(null);
        }
      : undefined;
  const act: FolderActions | null = actions
    ? { ...actions, onRename: (path) => setRenaming(selKey({ kind: "folder", path })) }
    : null;
  const folders = buildTree([...hosts.map((h) => h.folder), ...extraFolders]);
  const current = selKey(sel);
  // The selected item is the tab stop unless it is gone or collapsed away; then the first item is.
  const shown = (s: Sel) =>
    s.kind === "recent" || s.kind === "connected"
      ? true
      : s.kind === "view"
        ? views.some((v) => v.id === s.id)
        : s.path.length === 0 ||
          ([...hosts.map((h) => h.folder), ...extraFolders].some((p) => s.path.every((x, i) => p[i] === x)) &&
            s.path
              .slice(0, -1)
              .every((_, i) => !collapsed.has(selKey({ kind: "folder", path: s.path.slice(0, i + 1) }))));
  const tabStop = shown(sel) ? current : selKey({ kind: "recent" });

  const toggle = (k: string, open?: boolean) =>
    setCollapsed((c) => {
      const n = new Set(c);
      if (open ?? n.has(k)) n.delete(k);
      else n.add(k);
      return n;
    });

  function onKey(e: KeyboardEvent) {
    if (!tree.current) return;
    const items = [...tree.current.querySelectorAll<HTMLElement>('[role="treeitem"]')].filter(
      (x) => !x.closest('.reveal[data-open="false"]'),
    );
    const i = items.findIndex((x) => x === document.activeElement);
    if (i < 0) return;
    const to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: items.length - 1 }[e.key];
    if (to !== undefined) {
      e.preventDefault();
      items[Math.max(0, Math.min(items.length - 1, to))]?.focus();
    }
  }

  function item(s: Sel, label: ReactNode, opts: { count?: number; level?: number; drop?: string[]; node?: Node } = {}) {
    const k = selKey(s);
    const n = opts.node;
    const open = n ? !collapsed.has(k) : undefined;
    const drop = opts.drop;
    const refused = !!drop && !!dragFolder && within(drop, dragFolder);
    const cut = !!n && !!clip?.isCut({ folder: n.path });
    const dropProps = drop && {
      onDragOver: (e: DragEvent) => {
        if (refused) return;
        e.preventDefault();
        setOver(k);
      },
      onDragLeave: () => setOver((o) => (o === k ? null : o)),
      onDrop: async (e: DragEvent) => {
        e.preventDefault();
        setOver(null);
        const raw = e.dataTransfer?.getData(FOLDER_MIME);
        if (!raw) return onError(await dropOn(drop));
        const from = folderPayload(raw);
        // Malformed, onto itself or a descendant, or already in that folder: nothing to do.
        if (!from || within(drop, from) || from.slice(0, -1).join("/") === drop.join("/")) return;
        const r = await moveFolderTo(from, drop);
        onError(r.msg);
        if (r.to) onFolderMoved?.(from, r.to);
      },
    };
    return (
      <div
        role="treeitem"
        aria-selected={current === k}
        aria-expanded={n && n.children.length ? open : undefined}
        aria-level={opts.level ?? 1}
        tabIndex={tabStop === k ? 0 : -1}
        className={`ti${opts.drop ? " drop-target" : ""}`}
        // Not while its name is being edited: the field's text selection must not start a drag.
        draggable={n && renaming !== k ? true : undefined}
        onDragStart={
          n &&
          ((e: DragEvent) => {
            e.dataTransfer.setData(FOLDER_MIME, JSON.stringify(n.path));
            e.dataTransfer.effectAllowed = "move";
            setDragFolder(n.path);
          })
        }
        onDragEnd={n && (() => setDragFolder(null))}
        data-over={over === k}
        data-cut={cut || undefined}
        // oxlint-disable-next-line jsx-a11y/role-supports-aria-props -- ARIA 1.3 aria-description (ruling P23); the rule's table predates it
        aria-description={cut ? CUT_DESC : undefined}
        ref={refocus(k)}
        onContextMenu={
          drop && act
            ? (e: MouseEvent<HTMLElement>) => {
                if (viaBackdrop(e)) return;
                setMenuPath(drop);
                menu.onContextMenu()(e);
              }
            : undefined
        }
        style={{ paddingLeft: 10 + ((opts.level ?? 1) - 1) * 14 }}
        onClick={() => onSelect(s)}
        onKeyDown={(e) => {
          if (e.target !== e.currentTarget) return;
          const key = clipKey(e);
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onSelect(s);
          } else if (drop && act && isMenuKey(e)) {
            setMenuPath(drop);
            menu.onKey("", e);
          } else if (n && act && e.key === "F2") {
            e.preventDefault();
            act.onRename(n.path);
          } else if (n && act && e.key === "Delete") {
            e.preventDefault();
            act.onDelete(n.path);
          } else if (drop && clip && key) {
            e.preventDefault();
            const marked = { hosts: [], folders: [drop] };
            if (key === "v") void clip.paste(drop);
            // The top level itself can't be cut or copied.
            else if (drop.length) (key === "x" ? clip.cut : clip.copy)(marked);
          } else if (clip && key === "v") {
            // Not a folder (Recent, Connected, a view): nothing to paste into, so the top level (P81).
            e.preventDefault();
            void clip.paste([]);
          } else if (e.key === "Escape" && clip?.clip && menu.openFor === null) {
            // (An open menu takes Esc for itself.)
            e.preventDefault();
            clip.clear();
          } else if (n && n.children.length && (e.key === "ArrowRight" || e.key === "ArrowLeft")) {
            e.preventDefault();
            toggle(k, e.key === "ArrowRight");
          }
        }}
        {...dropProps}
      >
        {n && n.children.length > 0 ? (
          <span
            className="caret"
            data-open={open}
            aria-hidden="true"
            onClick={(e) => {
              e.stopPropagation();
              toggle(k);
            }}
          >
            ▸
          </span>
        ) : (
          <span className="caret" aria-hidden="true" />
        )}
        {n && <Icon name="folder" className="ti-folder" />}
        {n && actions && renaming === k ? (
          <FolderNameInput
            name={n.name}
            onSave={async (name) => {
              const e = await actions.onRename(n.path, name);
              if (!e) renamedTo.current = selKey({ kind: "folder", path: [...n.path.slice(0, -1), name] });
              return e;
            }}
            onDone={(byKey) => {
              setRenaming(null);
              // After a blur the user has put focus somewhere else: leave it there.
              if (byKey) setFocusKey(renamedTo.current ?? k);
              renamedTo.current = null;
            }}
          />
        ) : (
          <span className="ti-label">{label}</span>
        )}
        {opts.count !== undefined && <span className="count">{opts.count}</span>}
      </div>
    );
  }

  const renderNodes = (ns: Node[], level: number): ReactNode =>
    ns.map((n) => {
      const k = selKey({ kind: "folder", path: n.path });
      return (
        <li key={k} role="none">
          {item({ kind: "folder", path: n.path }, n.name, { level, drop: n.path, node: n })}
          {n.children.length > 0 && (
            <div className="reveal" data-open={!collapsed.has(k)}>
              <ul role="group">{renderNodes(n.children, level + 1)}</ul>
            </div>
          )}
        </li>
      );
    });

  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- a right-click on the blank area is a pointer shortcut; the keyboard pastes to the top level on All hosts
    <nav
      className="tree"
      aria-label="Folders"
      onContextMenu={(e) => {
        if (viaBackdrop(e)) return;
        // The blank area pastes to the top level (P81); folders open their own menu. Recent, Connected, a view and
        // New view have none, and the webview's native menu stays suppressed there too (A-09).
        if (e.target instanceof Element && e.target.closest('[role="treeitem"], button')) return e.preventDefault();
        if (!act) return;
        setMenuPath([]);
        menu.onContextMenu()(e);
      }}
    >
      <ul role="tree" aria-label="Hosts and folders" ref={tree} onKeyDown={onKey}>
        <li role="none">{item({ kind: "recent" }, "Recent")}</li>
        <li role="none">{item({ kind: "connected" }, "Connected", { count: connectedCount })}</li>
        <li role="none" className="tree-head">
          Views
        </li>
        {views.flatMap((v) =>
          // Saved views always carry an id; a form without one is not listed.
          v.id
            ? [
                <li role="none" key={v.id}>
                  {item({ kind: "view", id: v.id }, v.label, { level: 2 })}
                </li>,
              ]
            : [],
        )}
        <li role="none">
          <button className="link-btn tree-new" onClick={onNewView}>
            <Icon name="add" />
            New view
          </button>
        </li>
        <li role="none" className="tree-head">
          {vault?.name ?? "Vault"}
        </li>
        <li role="none">{item({ kind: "folder", path: [] }, "All hosts", { count: hosts.length, drop: [] })}</li>
        {renderNodes(folders, 2)}
      </ul>
      {act && (
        <ItemMenu
          m={menu}
          items={treeItems(menuPath, act, clip)}
          menuLabel={menuPath.length ? `Actions for folder ${menuPath.join("/")}` : "Folder actions"}
        />
      )}
      <div className="tree-foot">
        <button className="link-btn" onClick={onOpenKeychain}>
          Keychain
        </button>
      </div>
    </nav>
  );
}
