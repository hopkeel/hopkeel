import { useRef, useState, type DragEvent, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import { commands } from "../../bindings";
import { isAppError } from "../../app/guards";
import { moveFolderPrefs } from "../../extensions/prefs";
import { bulk, errText, useHosts } from "../../state/hosts";
import { FOLDER_MIME } from "./HostTable";
import { parseViewQuery } from "./viewQuery";
import { editorFolderMoved, editorHostMoved } from "../../state/ui";
import { Icon } from "../../app/icons";
import { CUT_DESC, clipKey, type HostClipboard } from "./clipboard";
import { TreeMenu, treeMenuHasItems, type TreeMenuAt } from "./TreeMenu";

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

/**
 * Moves folder `from` (hosts, settings and tunnels with it) under `toParent`. Returns a notice: the error,
 * or that a saved view still names the old path (views are not rewritten); null on a quiet success.
 */
export async function moveFolderTo(from: string[], toParent: string[]): Promise<{ msg: string | null; to?: string[] }> {
  const old = from.join("/").toLowerCase();
  const named = useHosts
    .getState()
    .views.filter((v) =>
      parseViewQuery(v.query).some(
        (t) => t.k === "folder" && (t.v.toLowerCase() === old || t.v.toLowerCase().startsWith(`${old}/`)),
      ),
    );
  const to = [...toParent, ...from.slice(-1)];
  try {
    await commands.moveFolder(from, toParent);
  } catch (e) {
    // NotFound: nothing is stored in the folder yet (it only exists in the tab), so the move is a rename here.
    if (isAppError(e) && e.kind === "NotFound") {
      editorFolderMoved(from, to);
      return { msg: null, to };
    }
    // A failed commit leaves the move on disk: show what is there.
    await useHosts.getState().refresh();
    return { msg: errText(e) };
  }
  moveFolderPrefs(from, to);
  editorFolderMoved(from, to);
  await useHosts.getState().refresh();
  const msg = named.length
    ? `Moved. ${named.map((v) => v.label).join(", ")} still filters on ${from.join("/")}.`
    : null;
  return { msg, to };
}

/** Whether `p` is `base` or inside it. */
export const within = (p: string[], base: string[]) => base.every((x, i) => p[i] === x);

/** The folder path a drag carries, or null when the payload is not a list of names. */
function folderPayload(raw: string): string[] | null {
  try {
    const p: unknown = JSON.parse(raw);
    return Array.isArray(p) && p.length > 0 && p.every((x) => typeof x === "string") ? p : null;
  } catch {
    return null;
  }
}

/** Moves hosts into `target` (a drop or a Cut-paste); an editor open on one of them follows it (P83). A host already
 * there is left alone, so its editor is not told it moved. */
export function moveHostsTo(ids: string[], target: string[]) {
  const { hosts } = useHosts.getState();
  const moving = ids.filter((id) => hosts.find((h) => h.id === id)?.folder.join("/") !== target.join("/"));
  return bulk(moving, (id) => commands.moveHost(id, target).then(() => editorHostMoved(id, target)));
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
  /** Cut / Copy / Paste of folders (menu and Cmd/Ctrl+X/C/V); without it the tree has no menu. */
  clip?: HostClipboard;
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
}: Props) {
  const hosts = useHosts((s) => s.hosts);
  const views = useHosts((s) => s.views);
  const vault = useHosts((s) => s.vault);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [over, setOver] = useState<string | null>(null);
  // Not readable during dragover (the payload is protected then), so kept here.
  const [dragFolder, setDragFolder] = useState<string[] | null>(null);
  const tree = useRef<HTMLUListElement>(null);
  const [menuAt, setMenuAt] = useState<TreeMenuAt | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  /** Opens the menu for `path` if it has anything to offer there; true when it did. */
  const openMenu = (at: TreeMenuAt) => {
    if (!clip || !treeMenuHasItems(clip, at.path)) return false;
    setMenuAt(at);
    setMenuOpen(true);
    return true;
  };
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
        draggable={n ? true : undefined}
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
        onContextMenu={
          drop &&
          ((e: MouseEvent<HTMLElement>) => {
            const at = { path: drop, el: e.currentTarget, x: e.clientX, y: e.clientY, byKey: false };
            if (openMenu(at)) e.preventDefault();
          })
        }
        style={{ paddingLeft: 10 + ((opts.level ?? 1) - 1) * 14 }}
        onClick={() => onSelect(s)}
        onKeyDown={(e) => {
          if (e.target !== e.currentTarget) return;
          const key = clipKey(e);
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onSelect(s);
          } else if (drop && clip && (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10"))) {
            const at = { path: drop, el: e.currentTarget, x: 0, y: 0, byKey: true };
            if (openMenu(at)) e.preventDefault();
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
          } else if (e.key === "Escape" && clip?.clip && !menuOpen) {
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
        <span className="ti-label">{label}</span>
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
        // The blank area pastes to the top level (P81); items open their own menu.
        if (e.target instanceof Element && e.target.closest('[role="treeitem"], button')) return;
        if (openMenu({ path: [], el: null, x: e.clientX, y: e.clientY, byKey: false })) e.preventDefault();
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
      {clip && <TreeMenu at={menuAt} open={menuOpen} onOpenChange={setMenuOpen} clip={clip} />}
      <div className="tree-foot">
        <button className="link-btn" onClick={onOpenKeychain}>
          Keychain
        </button>
      </div>
    </nav>
  );
}
