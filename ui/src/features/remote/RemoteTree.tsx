import { useState, type ReactNode } from "react";
import { Icon } from "../../app/icons";
import { OsGlyph } from "../os/OsGlyph";
import type { Sel } from "../hosts/FolderTree";
import { requestEditor } from "../../state/ui";
import { Beta } from "./Beta";
import { useRemote } from "./store";

type Group = { name: string; path: string[]; children: Group[] };
const DESKTOP = { shape: "desktop", mark: null } as const;

/** The connection groups of a server's list, as a tree (outermost first, by name). */
export function groupTree(paths: readonly (readonly string[])[]): Group[] {
  const root: Group[] = [];
  for (const p of paths)
    p.reduce<Group[]>((level, name, i) => {
      let g = level.find((x) => x.name === name);
      if (!g) level.push((g = { name, path: p.slice(0, i + 1), children: [] }));
      return g.children;
    }, root);
  const sort = (gs: Group[]): Group[] =>
    gs.sort((a, b) => a.name.localeCompare(b.name)).map((g) => ({ ...g, children: sort(g.children) }));
  return sort(root);
}

/** A tree item's key: JSON, so no server id or group name (which may hold "/" or ":") can collide with another. */
export const remoteKey = (server: string, path: readonly string[]) => `remote:${JSON.stringify([server, ...path])}`;

/** Hosts' tree, below the vaults (M3b G4): each remote desktop server as a top-level folder, its groups inside, then
 * Add Guacamole server… (board GuacHosts). */
export function RemoteTree({
  sel,
  tabStop,
  onSelect,
}: Readonly<{ sel: Sel; tabStop: string; onSelect: (s: Sel) => void }>) {
  const servers = useRemote((s) => s.servers);
  const conns = useRemote((s) => s.conns);
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const current = sel.kind === "remote" ? remoteKey(sel.server, sel.path) : null;
  const toggle = (k: string, open?: boolean) =>
    setCollapsed((c) => {
      const n = new Set(c);
      if (open ?? n.has(k)) n.delete(k);
      else n.add(k);
      return n;
    });

  function item(server: string, path: string[], level: number, label: ReactNode, mark: ReactNode, kids: boolean) {
    const k = remoteKey(server, path);
    const open = !collapsed.has(k);
    const s: Sel = { kind: "remote", server, path };
    return (
      <div
        role="treeitem"
        aria-selected={current === k}
        aria-expanded={kids ? open : undefined}
        aria-level={level}
        tabIndex={tabStop === k ? 0 : -1}
        className="ti"
        style={{ paddingLeft: 10 + (level - 1) * 14 }}
        onClick={() => onSelect(s)}
        onKeyDown={(e) => {
          if (e.target !== e.currentTarget) return;
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onSelect(s);
          } else if (kids && (e.key === "ArrowRight" || e.key === "ArrowLeft")) {
            e.preventDefault();
            toggle(k, e.key === "ArrowRight");
          }
        }}
      >
        <span
          className="caret"
          data-open={kids ? open : undefined}
          aria-hidden="true"
          onClick={(e) => {
            if (!kids) return;
            e.stopPropagation();
            toggle(k);
          }}
        >
          {kids ? "▸" : null}
        </span>
        {mark}
        <span className="ti-label">{label}</span>
      </div>
    );
  }

  const groups = (server: string, gs: Group[], level: number): ReactNode =>
    gs.map((g) => {
      const k = remoteKey(server, g.path);
      return (
        <li key={k} role="none">
          {item(server, g.path, level, g.name, <Icon name="folder" className="ti-folder" />, g.children.length > 0)}
          {g.children.length > 0 && (
            <div className="reveal" data-open={!collapsed.has(k)}>
              <ul role="group">{groups(server, g.children, level + 1)}</ul>
            </div>
          )}
        </li>
      );
    });

  const list = servers.map((s) => {
    const c = conns[s.id];
    const gs = c?.status === "loaded" ? groupTree(c.list.map((x) => x.groups)) : [];
    const k = remoteKey(s.id, []);
    return (
      <li key={s.id} role="none" className="rt-server">
        {item(
          s.id,
          [],
          1,
          <>
            {s.name} <Beta />
          </>,
          <span className="ti-folder rt-mark" aria-hidden="true">
            <OsGlyph glyph={DESKTOP} />
          </span>,
          gs.length > 0,
        )}
        {gs.length > 0 && (
          <div className="reveal" data-open={!collapsed.has(k)}>
            <ul role="group">{groups(s.id, gs, 2)}</ul>
          </div>
        )}
      </li>
    );
  });
  return (
    <>
      {list}
      <li role="none">
        <button className="link-btn tree-new" onClick={() => requestEditor({ kind: "guac-add" })}>
          <Icon name="add" />
          Add Guacamole server…
        </button>
      </li>
    </>
  );
}
