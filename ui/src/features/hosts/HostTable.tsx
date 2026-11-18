import * as Menu from "@radix-ui/react-dropdown-menu";
import { useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import type { HostSummary } from "../../bindings";
import { useHosts } from "../../state/hosts";

type Props = {
  hosts: HostSummary[];
  view: "list" | "grid";
  connected: Set<string>;
  onOpen: (id: string) => void;
  onEdit: (id: string) => void;
  onDuplicate: (id: string) => void;
  onMove: (ids: string[]) => void;
  onDelete: (id: string) => void;
  onAddTag: (ids: string[]) => void;
  /** Called from the handlers that change the selection: the checked ids and the last row clicked or arrowed to.
   * The parent prunes both against `hosts`, as the table does when the listing changes. */
  onSelectionChange?: (sel: readonly string[], current: string | null) => void;
};

/** Marks drags that carry host rows; anything else (a file from the OS) is external. */
export const HOST_MIME = "application/x-hopline-hosts";
/** Blocks external drops at the document so a dropped file never navigates the webview. */
export function guardExternalDrops(doc: Document) {
  const block = (e: DragEvent) => {
    if (!e.dataTransfer?.types.includes(HOST_MIME)) {
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = "none";
    }
  };
  doc.addEventListener("dragover", block);
  doc.addEventListener("drop", block);
  return () => {
    doc.removeEventListener("dragover", block);
    doc.removeEventListener("drop", block);
  };
}

export const route = (h: HostSummary) => [...h.chain_labels, h.hostname].join(" › ");

export function HostTable(p: Props) {
  const { hosts, view, connected, onSelectionChange } = p;
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [focus, setFocus] = useState(0);
  /** The last row clicked or arrowed to; drives the details panel when nothing is selected. */
  const [current, setCurrent] = useState<string | null>(null);
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const anchor = useRef(0);
  const rows = useRef<(HTMLElement | null)[]>([]);

  // Drop selections that left the current listing (folder switch, filter, delete); adjusted during render.
  const key = hosts.map((h) => h.id).join();
  const [seenKey, setSeenKey] = useState(key);
  if (key !== seenKey) {
    setSeenKey(key);
    setSel((s) => new Set([...s].filter((id) => hosts.some((h) => h.id === id))));
    setCurrent((c) => (c && hosts.some((h) => h.id === c) ? c : null));
    setFocus((f) => Math.min(f, Math.max(hosts.length - 1, 0)));
  }

  // Every selection change goes through here, from an event handler (R-04).
  const select = (s: Set<string>, c: string | null) => {
    setSel(s);
    setCurrent(c);
    onSelectionChange?.([...s], c);
  };
  const toggled = (id: string) => {
    const n = new Set(sel);
    if (n.has(id)) n.delete(id);
    else n.add(id);
    return n;
  };
  const moveFocus = (i: number, s: Set<string> = sel) => {
    const j = Math.max(0, Math.min(hosts.length - 1, i));
    setFocus(j);
    select(s, hosts[j]?.id ?? null);
    rows.current[j]?.focus();
  };

  function onClick(e: MouseEvent, i: number) {
    const id = hosts[i]?.id;
    if (id === undefined) return;
    setFocus(i);
    if (e.shiftKey) {
      const [a, b] = [Math.min(anchor.current, i), Math.max(anchor.current, i)];
      select(new Set(hosts.slice(a, b + 1).map((h) => h.id)), id);
      return;
    }
    anchor.current = i;
    select(e.metaKey || e.ctrlKey ? toggled(id) : sel, id);
  }

  function onKey(e: KeyboardEvent, i: number) {
    if (e.target !== e.currentTarget) return; // keys inside the row's own controls
    const id = hosts[i]?.id;
    if (id === undefined) return;
    const to = {
      ArrowDown: i + 1,
      ArrowRight: i + 1,
      ArrowUp: i - 1,
      ArrowLeft: i - 1,
      Home: 0,
      End: hosts.length - 1,
    }[e.key];
    if (to !== undefined) {
      e.preventDefault();
      const target = hosts[Math.max(0, Math.min(hosts.length - 1, to))];
      moveFocus(to, e.shiftKey && target ? new Set(sel).add(target.id) : sel);
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      p.onOpen(id);
    } else if (e.key === " ") {
      e.preventDefault();
      anchor.current = i;
      select(toggled(id), current);
    } else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
      e.preventDefault();
      setMenuFor(id);
    }
  }

  function onDragStart(e: React.DragEvent, id: string) {
    const ids = sel.has(id) ? [...sel] : [id];
    useHosts.setState({ dragging: ids });
    e.dataTransfer?.setData(HOST_MIME, ids.join(","));
    if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
  }

  const selected = [...sel];
  const rowProps = (h: HostSummary, i: number) => ({
    role: "row",
    ref: (el: HTMLElement | null) => {
      rows.current[i] = el;
    },
    "aria-label": `${h.label}, ${route(h)}`,
    "aria-selected": sel.has(h.id),
    // The rail's host when nothing is checked: drawn like a selected row.
    "aria-current": (!sel.size && current === h.id) || undefined,
    tabIndex: i === focus ? 0 : -1,
    draggable: true,
    onClick: (e: MouseEvent) => onClick(e, i),
    onDoubleClick: (e: MouseEvent) => {
      if (!(e.target instanceof Element && e.target.closest("input, button"))) p.onOpen(h.id);
    },
    onKeyDown: (e: KeyboardEvent) => onKey(e, i),
    onContextMenu: (e: MouseEvent) => {
      e.preventDefault();
      setMenuFor(h.id);
    },
    onDragStart: (e: React.DragEvent) => onDragStart(e, h.id),
    onDragEnd: () => useHosts.setState({ dragging: [] }),
  });
  const check = (h: HostSummary) => (
    <input
      type="checkbox"
      className="ht-check"
      aria-label={`Select ${h.label}`}
      checked={sel.has(h.id)}
      onClick={(e) => e.stopPropagation()}
      onChange={() => select(toggled(h.id), current)}
    />
  );
  const dot = (h: HostSummary) => (
    <span
      className="ht-dot"
      data-on={connected.has(h.id)}
      title={connected.has(h.id) ? "Connected" : undefined}
      aria-label={connected.has(h.id) ? "connected" : undefined}
    />
  );
  const tags = (h: HostSummary) =>
    h.tags.map((t) => (
      <span key={t} className="tag">
        #{t}
      </span>
    ));
  const actions = (h: HostSummary) => (
    <Menu.Root open={menuFor === h.id} onOpenChange={(o) => setMenuFor(o ? h.id : null)}>
      <Menu.Trigger className="icon-btn" aria-label={`Actions for ${h.label}`} onClick={(e) => e.stopPropagation()}>
        ⋯
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Content className="menu" align="end" sideOffset={4}>
          <Menu.Item className="menu-item" onSelect={() => p.onOpen(h.id)}>
            Connect
          </Menu.Item>
          <Menu.Item className="menu-item" onSelect={() => p.onEdit(h.id)}>
            Edit
          </Menu.Item>
          <Menu.Item className="menu-item" onSelect={() => p.onDuplicate(h.id)}>
            Duplicate
          </Menu.Item>
          <Menu.Item className="menu-item" onSelect={() => p.onMove(sel.has(h.id) ? selected : [h.id])}>
            Move to…
          </Menu.Item>
          <Menu.Separator className="menu-sep" />
          <Menu.Item className="menu-item danger" onSelect={() => p.onDelete(h.id)}>
            Delete
          </Menu.Item>
        </Menu.Content>
      </Menu.Portal>
    </Menu.Root>
  );

  return (
    <div className="ht">
      <div className="reveal" data-open={sel.size > 0}>
        <div>
          {sel.size > 0 && (
            <div role="toolbar" aria-label="Selection" className="selbar">
              <span>
                {sel.size} {sel.size === 1 ? "host" : "hosts"} selected
              </span>
              <button className="btn btn-sm btn-primary" onClick={() => selected.forEach(p.onOpen)}>
                Connect all
              </button>
              <button className="btn btn-sm" onClick={() => p.onMove(selected)}>
                Move to…
              </button>
              <button className="btn btn-sm" onClick={() => p.onAddTag(selected)}>
                Add tag
              </button>
              <button className="btn btn-sm" onClick={() => select(new Set(), current)}>
                Clear
              </button>
            </div>
          )}
        </div>
      </div>
      {hosts.length === 0 ? (
        <p className="empty">No hosts here.</p>
      ) : view === "list" ? (
        // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-to-interactive-role -- APG data grid: a table with role="grid" and keyboard row navigation
        <table role="grid" aria-label="Hosts" aria-multiselectable="true" className="ht-list">
          <thead>
            <tr>
              <th>
                <span className="sr">Select</span>
              </th>
              <th>Name</th>
              <th>Route</th>
              <th>Tags</th>
              <th>
                <span className="sr">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {hosts.map((h, i) => (
              <tr key={h.id} {...rowProps(h, i)}>
                <td>{check(h)}</td>
                <td>
                  <span className="ht-name">
                    {dot(h)}
                    {h.label}
                  </span>
                </td>
                <td className="mono">{route(h)}</td>
                <td>{tags(h)}</td>
                <td className="ht-act">{actions(h)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <div role="grid" aria-label="Hosts" aria-multiselectable="true" className="ht-grid">
          {hosts.map((h, i) => (
            <div key={h.id} className="tile" {...rowProps(h, i)}>
              <div role="gridcell" className="tile-top">
                {check(h)}
                {dot(h)}
                <span className="ht-name">{h.label}</span>
                {actions(h)}
              </div>
              <div role="gridcell" className="mono dim">
                {route(h)}
              </div>
              <div role="gridcell">{tags(h)}</div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
