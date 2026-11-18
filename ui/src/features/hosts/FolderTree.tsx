import { useRef, useState, type DragEvent, type KeyboardEvent, type ReactNode } from "react";
import { commands } from "../../bindings";
import { mutate, useHosts } from "../../state/hosts";

export type Sel = { kind: "recent" } | { kind: "connected" } | { kind: "view"; id: string } | { kind: "folder"; path: string[] };
export const selKey = (s: Sel) => (s.kind === "folder" ? `folder:${s.path.join("/")}` : s.kind === "view" ? `view:${s.id}` : s.kind);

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
  const sort = (ns: Node[]) => { ns.sort((a, b) => a.name.localeCompare(b.name)); ns.forEach((x) => sort(x.children)); };
  sort(root.children);
  return root.children;
}

/** Moves the dragged hosts (or every host of a dragged folder) into `target`. */
export async function dropOn(target: string[]) {
  const { dragging, dragFolder, hosts } = useHosts.getState();
  useHosts.setState({ dragging: [], dragFolder: null });
  let moves: [string, string[]][];
  if (dragFolder) {
    // A folder dropped on itself or inside itself would loop.
    if (target.length >= dragFolder.length && dragFolder.every((s, i) => target[i] === s)) return null;
    const keep = dragFolder.length - 1;
    moves = hosts.filter((h) => dragFolder.every((s, i) => h.folder[i] === s)).map((h) => [h.id, target.concat(h.folder.slice(keep))]);
  } else moves = dragging.map((id) => [id, target]);
  if (!moves.length) return null;
  return mutate(() => Promise.all(moves.map(([id, f]) => commands.moveHost(id, f))));
}

type Props = {
  sel: Sel;
  onSelect: (s: Sel) => void;
  connectedCount: number;
  extraFolders: string[][];
  onNewView: () => void;
  onOpenKeychain: () => void;
  onError: (e: string | null) => void;
};

export function FolderTree({ sel, onSelect, connectedCount, extraFolders, onNewView, onOpenKeychain, onError }: Props) {
  const hosts = useHosts((s) => s.hosts);
  const views = useHosts((s) => s.views);
  const vault = useHosts((s) => s.vault);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [over, setOver] = useState<string | null>(null);
  const tree = useRef<HTMLUListElement>(null);
  const folders = buildTree([...hosts.map((h) => h.folder), ...extraFolders]);
  const current = selKey(sel);

  const toggle = (k: string, open?: boolean) => setCollapsed((c) => { const n = new Set(c); (open ?? n.has(k)) ? n.delete(k) : n.add(k); return n; });

  function onKey(e: KeyboardEvent) {
    const items = [...tree.current!.querySelectorAll<HTMLElement>('[role="treeitem"]')].filter((x) => !x.closest('.reveal[data-open="false"]'));
    const i = items.indexOf(document.activeElement as HTMLElement);
    if (i < 0) return;
    const to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: items.length - 1 }[e.key];
    if (to !== undefined) { e.preventDefault(); items[Math.max(0, Math.min(items.length - 1, to))].focus(); }
  }

  function item(s: Sel, label: ReactNode, opts: { count?: number; level?: number; drop?: string[]; node?: Node } = {}) {
    const k = selKey(s);
    const n = opts.node;
    const open = n ? !collapsed.has(k) : undefined;
    const dropProps = opts.drop && {
      onDragOver: (e: DragEvent) => { e.preventDefault(); setOver(k); },
      onDragLeave: () => setOver((o) => (o === k ? null : o)),
      onDrop: async (e: DragEvent) => { e.preventDefault(); setOver(null); const err = await dropOn(opts.drop!); onError(err); },
    };
    return (
      <div role="treeitem" aria-selected={current === k} aria-expanded={n && n.children.length ? open : undefined} aria-level={opts.level ?? 1}
        tabIndex={current === k ? 0 : -1} className={`ti${opts.drop ? " drop-target" : ""}`} data-over={over === k}
        style={{ paddingLeft: 10 + ((opts.level ?? 1) - 1) * 14 }}
        draggable={!!n}
        onDragStart={n && ((e: DragEvent) => { e.stopPropagation(); useHosts.setState({ dragFolder: n.path, dragging: [] }); e.dataTransfer?.setData("text/plain", n.path.join("/")); })}
        onDragEnd={n && (() => useHosts.setState({ dragFolder: null }))}
        onClick={() => onSelect(s)}
        onKeyDown={(e) => {
          if (e.target !== e.currentTarget) return;
          if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onSelect(s); }
          else if (n && n.children.length && (e.key === "ArrowRight" || e.key === "ArrowLeft")) { e.preventDefault(); toggle(k, e.key === "ArrowRight"); }
        }}
        {...dropProps}>
        {n && n.children.length > 0
          ? <span className="caret" data-open={open} aria-hidden="true" onClick={(e) => { e.stopPropagation(); toggle(k); }}>▸</span>
          : <span className="caret" aria-hidden="true" />}
        <span className="ti-label">{label}</span>
        {opts.count !== undefined && <span className="count">{opts.count}</span>}
      </div>
    );
  }

  const renderNodes = (ns: Node[], level: number): ReactNode => ns.map((n) => {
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
    <nav className="tree" aria-label="Folders">
      <ul role="tree" aria-label="Hosts and folders" ref={tree} onKeyDown={onKey}>
        <li role="none">{item({ kind: "recent" }, "Recent")}</li>
        <li role="none">{item({ kind: "connected" }, "Connected", { count: connectedCount })}</li>
        <li role="none" className="tree-head">Views</li>
        {views.map((v) => <li role="none" key={v.id}>{item({ kind: "view", id: v.id! }, v.label, { level: 2 })}</li>)}
        <li role="none"><button className="link-btn tree-new" onClick={onNewView}>+ New view</button></li>
        <li role="none" className="tree-head">{vault?.name ?? "Vault"}</li>
        <li role="none">{item({ kind: "folder", path: [] }, "All hosts", { count: hosts.length, drop: [] })}</li>
        {renderNodes(folders, 2)}
      </ul>
      <div className="tree-foot">
        <button className="link-btn" onClick={onOpenKeychain}>Keychain</button>
      </div>
    </nav>
  );
}
