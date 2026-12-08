import { RemoteTree, remoteKey } from "../remote/RemoteTree";
import { Fragment, useRef, useState, type DragEvent, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import { viaBackdrop } from "../../app/menus";
import { ItemMenu, isMenuKey, useItemMenu } from "../../app/ItemMenu";
import { teamIds, useHosts } from "../../state/hosts";
import { requestEditor } from "../../state/ui";
import { FOLDER_MIME } from "./HostTable";
import { hostsMayLand, moveFolderTo, moveHostsTo, takesDrops, within } from "./moves";
import { Icon } from "../../app/icons";
import { CUT_DESC, clipKey, type HostClipboard } from "./clipboard";
import { useVaultTab } from "../vaults/store";
import { SyncFooter } from "../vaults/SyncFooter";
import { vaultMenuItems } from "../vaults/vaultActions";
import { FolderNameInput, treeItems, type FolderActions } from "./TreeMenu";

/** `vault` names a team vault's section; absent, the folder is in the personal vault. */
export type Sel =
  | { kind: "recent" }
  | { kind: "connected" }
  | { kind: "view"; id: string }
  | { kind: "folder"; path: string[]; vault?: string }
  /** A remote desktop server's group (M3b): `path` is its connection groups, outermost first; [] the server. */
  | { kind: "remote"; server: string; path: string[] };
export const selKey = (s: Sel) =>
  s.kind === "remote"
    ? remoteKey(s.server, s.path)
    : s.kind === "folder"
      ? `folder${s.vault ? `@${s.vault}` : ""}:${s.path.join("/")}`
      : s.kind === "view"
        ? `view:${s.id}`
        : s.kind;
/** A folder that exists only in the tab (no host or settings stored in it yet), in `vault` (absent: personal). */
export type ExtraFolder = { vault?: string; path: string[] };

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
export async function dropOn(target: string[], vault?: string) {
  const { dragging } = useHosts.getState();
  useHosts.setState({ dragging: [] });
  return dragging.length ? moveHostsTo(dragging, target, vault) : null;
}

type Props = {
  sel: Sel;
  onSelect: (s: Sel) => void;
  connectedCount: number;
  extraFolders: readonly ExtraFolder[];
  /** The heading of a team vault's section was activated: open its Vault tab. */
  onOpenVault?: (id: string) => void;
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
    onRename: (path: string[], name: string, vault?: string) => Promise<string | null>;
  };
};

export function FolderTree({
  sel,
  onSelect,
  connectedCount,
  extraFolders,
  onOpenVault,
  onNewView,
  onOpenKeychain,
  onError,
  onFolderMoved,
  clip,
  actions,
}: Props) {
  const allHosts = useHosts((s) => s.hosts);
  const views = useHosts((s) => s.views);
  const vault = useHosts((s) => s.vault);
  const vaults = useHosts((s) => s.vaults);
  const dragging = useHosts((s) => s.dragging);
  const teamSet = teamIds(vaults);
  // One vault in view: the personal tree, or the open team vault's section.
  const nav = useHosts((s) => s.navVault);
  const teams = vaults.filter((v) => v.role !== "owner" && v.id === nav);
  const personal = !teams.length;
  // The personal tree: every host outside the team sections.
  const hosts = allHosts.filter((h) => !teamSet.has(h.vault_id));
  const foldersOf = (v: string | undefined) =>
    allHosts.filter((h) => (v ? h.vault_id === v : !teamSet.has(h.vault_id))).map((h) => h.folder);
  const extrasOf = (v: string | undefined) => extraFolders.filter((x) => x.vault === v).map((x) => x.path);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [over, setOver] = useState<string | null>(null);
  // Not readable during dragover (the payload is protected then), so kept here.
  const [dragFolder, setDragFolder] = useState<string[] | null>(null);
  const tree = useRef<HTMLUListElement>(null);
  // One menu for the tree: the folder it opened on (`[]`: All hosts or the blank area).
  const menu = useItemMenu();
  const [menuPath, setMenuPath] = useState<string[]>([]);
  const [menuVault, setMenuVault] = useState<string | undefined>(undefined);
  // The vault heading's own menu ("Open vault"), one per heading.
  const vmenu = useItemMenu();
  const vmenuVault = teams.find((v) => v.id === vmenu.openFor);
  const setup = useVaultTab((s) => s.setup);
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
    ? { ...actions, onRename: (path, v) => setRenaming(selKey({ kind: "folder", path, vault: v })) }
    : null;
  const folders = buildTree([...foldersOf(undefined), ...extrasOf(undefined)]);
  const current = selKey(sel);
  // The selected item is the tab stop unless it is gone or collapsed away; then the first item is.
  const shown = (s: Sel) =>
    s.kind === "recent" || s.kind === "connected" || s.kind === "remote"
      ? true
      : s.kind === "view"
        ? views.some((v) => v.id === s.id)
        : s.path.length === 0 ||
          ([...foldersOf(s.vault), ...extrasOf(s.vault)].some((p) => s.path.every((x, i) => p[i] === x)) &&
            s.path
              .slice(0, -1)
              .every(
                (_, i) => !collapsed.has(selKey({ kind: "folder", path: s.path.slice(0, i + 1), vault: s.vault })),
              ));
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
    // A team vault's folders take menu actions but not drops (moves stay inside the personal vault); the clipboard
    // marks there, and pastes from another vault through the confirm (owner R3).
    const tv = s.kind === "folder" ? s.vault : undefined;
    const k = selKey(s);
    const n = opts.node;
    const open = n ? !collapsed.has(k) : undefined;
    const drop = takesDrops(tv) ? opts.drop : undefined;
    const menuDrop = opts.drop;
    const refused =
      (!!drop && !!dragFolder && within(drop, dragFolder)) ||
      // Hosts dragged from another vault cannot land here: no drop cursor, no highlight.
      (!!drop && !hostsMayLand(dragging, tv));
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
        if (!raw) return onError(await dropOn(drop, tv));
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
        className={`ti${drop && !refused ? " drop-target" : ""}`}
        // Not while its name is being edited: the field's text selection must not start a drag.
        draggable={n && !tv && renaming !== k ? true : undefined}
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
          menuDrop && act
            ? (e: MouseEvent<HTMLElement>) => {
                if (viaBackdrop(e)) return;
                setMenuPath(menuDrop);
                setMenuVault(tv);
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
          } else if (menuDrop && act && isMenuKey(e)) {
            setMenuPath(menuDrop);
            setMenuVault(tv);
            menu.onKey("", e);
          } else if (n && act && e.key === "F2") {
            e.preventDefault();
            act.onRename(n.path, tv);
          } else if (n && act && e.key === "Delete") {
            e.preventDefault();
            act.onDelete(n.path, tv);
          } else if (menuDrop && clip && key) {
            e.preventDefault();
            const marked = { hosts: [], folders: [menuDrop] };
            if (key === "v") void clip.paste(menuDrop);
            // The top level itself can't be cut or copied.
            else if (menuDrop.length) (key === "x" ? clip.cut : clip.copy)(marked);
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
              const e = await actions.onRename(n.path, name, tv);
              if (!e) renamedTo.current = selKey({ kind: "folder", path: [...n.path.slice(0, -1), name], vault: tv });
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

  const renderNodes = (ns: Node[], level: number, v?: string): ReactNode =>
    ns.map((n) => {
      const s: Sel = { kind: "folder", path: n.path, vault: v };
      const k = selKey(s);
      return (
        <li key={k} role="none">
          {item(s, n.name, { level, drop: n.path, node: n })}
          {n.children.length > 0 && (
            <div className="reveal" data-open={!collapsed.has(k)}>
              <ul role="group">{renderNodes(n.children, level + 1, v)}</ul>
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
        {personal && (
          <>
            <li role="none" className="tree-head">
              {vault?.name ?? "Vault"}
            </li>
            <li role="none">{item({ kind: "folder", path: [] }, "All hosts", { count: hosts.length, drop: [] })}</li>
            {renderNodes(folders, 2)}
          </>
        )}
        {teams.map((v) => {
          const vh = allHosts.filter((h) => h.vault_id === v.id);
          const nodes = buildTree([...vh.map((h) => h.folder), ...extrasOf(v.id)]);
          return (
            <Fragment key={v.id}>
              <li role="none" className="tree-head tree-head-vault">
                <button
                  type="button"
                  className="tree-vault"
                  aria-label={`Open vault ${v.name}`}
                  title="Open vault"
                  onClick={() => onOpenVault?.(v.id)}
                  onContextMenu={(e) => !viaBackdrop(e) && vmenu.onContextMenu(v.id)(e)}
                  onKeyDown={(e) => isMenuKey(e) && vmenu.onKey(v.id, e)}
                >
                  {v.name}
                </button>
              </li>
              <li role="none">
                {item({ kind: "folder", path: [], vault: v.id }, "All hosts", {
                  count: vh.length,
                  drop: [],
                })}
              </li>
              {renderNodes(nodes, 2, v.id)}
            </Fragment>
          );
        })}
        {setup && (
          <li role="none" className="tree-setup">
            <span className="tree-head-vault">{setup.label}</span>
            <Icon name="spinner" className="spin" />
            <span role="status">Setting up…</span>
          </li>
        )}
        <li role="none">
          <button
            className="link-btn tree-new"
            data-tour="team"
            onClick={() => requestEditor({ kind: "vault", mode: "clone" })}
          >
            <Icon name="add" />
            Add team vault
          </button>
        </li>
        <RemoteTree sel={sel} tabStop={tabStop} onSelect={onSelect} />
      </ul>
      {teams.length > 0 && (
        <ItemMenu
          m={vmenu}
          id={vmenu.openFor ?? ""}
          items={vmenuVault ? vaultMenuItems(vmenuVault) : []}
          menuLabel="Vault actions"
        />
      )}
      {act && (
        <ItemMenu
          m={menu}
          items={treeItems(menuPath, act, clip, menuVault)}
          menuLabel={menuPath.length ? `Actions for folder ${menuPath.join("/")}` : "Folder actions"}
        />
      )}
      <SyncFooter />
      <div className="tree-foot">
        <button className="link-btn" onClick={onOpenKeychain}>
          Keychain
        </button>
      </div>
    </nav>
  );
}
