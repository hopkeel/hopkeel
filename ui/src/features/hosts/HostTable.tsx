import { Menu } from "@base-ui/react/menu";
import { useEffect, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import type { HostSummary } from "../../bindings";
import { claimMenu, menuReplaced, releaseMenu, viaBackdrop } from "../../app/menus";
import { OS_DROP_ATTR } from "../../app/platform";
import { STATUS_LABEL } from "../../app/tabInfo";
import { useHosts } from "../../state/hosts";
import { browseFiles } from "../files/register";
import { LocalRow } from "../local/LocalRow";
import { useOsCache } from "../os/osCache";
import { osGlyph, osName } from "../os/osGlyph";
import { OsMark } from "../os/OsGlyph";
import { useShallow } from "zustand/shallow";
import { runningByHost, useTunnels } from "../tunnels/store";
import { openRunDialog } from "../snippets/runs";
import { Icon, IconButton } from "../../app/icons";
import { CUT_DESC, ClipItems, clipKey, pasteShown, type HostClipboard } from "./clipboard";

type Props = {
  hosts: HostSummary[];
  view: "list" | "grid";
  connected: Set<string>;
  /** Hosts with a session still connecting: their OS glyph carries the connecting badge. */
  connecting?: ReadonlySet<string>;
  onOpen: (id: string) => void;
  onEdit: (id: string) => void;
  onDuplicate: (id: string) => void;
  onDelete: (id: string) => void;
  onAddTag: (ids: string[]) => void;
  onExport: (ids: string[]) => void;
  /** Show the built-in "This device" row above the hosts (focus index -1). */
  local?: boolean;
  /** Called from the handlers that change the selection: the checked ids and the last row clicked or arrowed to.
   * The parent prunes both against `hosts`, as the table does when the listing changes. */
  onSelectionChange?: (sel: readonly string[], current: string | null) => void;
  /** Cut / Copy / Paste of hosts (row menu and Cmd/Ctrl+X/C/V). */
  clip?: HostClipboard;
};

/** Marks drags that carry host rows; anything else (a file from the OS) is external. */
export const HOST_MIME = "application/x-hopline-hosts";
/** Marks drags that carry a folder (its path as JSON). */
export const FOLDER_MIME = "application/x-hopline-folder";
/** Blocks external drops at the document so a dropped file never navigates the webview. Only the Files drop zone,
 * and only while the pointer is over it, lets the drag through (the native handler then delivers the paths). */
export function guardExternalDrops(doc: Document) {
  const block = (e: DragEvent) => {
    if (!e.dataTransfer?.types.includes(HOST_MIME) && !e.dataTransfer?.types.includes(FOLDER_MIME)) {
      e.preventDefault();
      const zone = e.target instanceof Element && e.target.closest(`[${OS_DROP_ATTR}]`);
      if (e.dataTransfer) e.dataTransfer.dropEffect = zone ? "copy" : "none";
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

const NONE: ReadonlySet<string> = new Set();

export function HostTable(p: Props) {
  const { hosts, view, connected, connecting = NONE, onSelectionChange } = p;
  const osCache = useOsCache((s) => s.entries);
  const running = useTunnels(useShallow((s) => runningByHost(s.rows)));
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [focus, setFocus] = useState(0);
  /** The last row clicked or arrowed to; drives the details panel when nothing is selected. */
  const [current, setCurrent] = useState<string | null>(null);
  const [menuFor, setMenuFor] = useState<string | null>(null);
  // Where a right-click opened the row menu; null when ⋯ (or the keyboard) opened it at the trigger.
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
  const closeMenu = () => setMenuFor(null);
  // R-05: unmounted while its menu is open, it gives the menu registry back.
  useEffect(() => (menuFor ? () => releaseMenu(`host:${menuFor}`) : undefined), [menuFor]);
  const anchor = useRef(0);
  const rows = useRef<(HTMLElement | null)[]>([]);
  const triggers = useRef<Record<string, HTMLButtonElement | null>>({});
  const localRow = useRef<HTMLElement | null>(null);
  const first = p.local ? -1 : 0;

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
    const j = Math.max(first, Math.min(hosts.length - 1, i));
    setFocus(j);
    if (j < 0) return localRow.current?.focus();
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
      Home: first,
      End: hosts.length - 1,
    }[e.key];
    if (to !== undefined) {
      e.preventDefault();
      // This device (above the first host) never joins a selection.
      const target = to >= 0 ? hosts[Math.min(hosts.length - 1, to)] : undefined;
      moveFocus(to, e.shiftKey && target ? new Set(sel).add(target.id) : sel);
      return;
    }
    const ck = p.clip && clipKey(e);
    if (p.clip && ck) {
      e.preventDefault();
      const h = hosts[i];
      if (ck === "v") void p.clip.paste(h?.folder ?? []);
      else (ck === "x" ? p.clip.cut : p.clip.copy)({ hosts: picked(id), folders: [] });
    } else if (e.key === "Escape" && p.clip?.clip && menuFor === null) {
      e.preventDefault();
      p.clip.clear();
    } else if (e.key === "Enter") {
      e.preventDefault();
      p.onOpen(id);
    } else if (e.key === " ") {
      e.preventDefault();
      anchor.current = i;
      select(toggled(id), current);
    } else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
      e.preventDefault();
      // Through the trigger, so the menu opens as from the keyboard: its first item takes focus.
      triggers.current[id]?.click();
    }
  }

  function onDragStart(e: React.DragEvent, id: string) {
    const ids = sel.has(id) ? [...sel] : [id];
    useHosts.setState({ dragging: ids });
    e.dataTransfer?.setData(HOST_MIME, ids.join(","));
    if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
  }

  const selected = [...sel];
  /** What a row's action covers: the whole selection when the row is in it, else the row alone. */
  const picked = (id: string) => (sel.has(id) ? selected : [id]);
  // The row is the grid's tab stop when focused there, or when there is no host row to hold it.
  const local = {
    tabIndex: focus < 0 || hosts.length === 0 ? 0 : -1,
    rowRef: (el: HTMLElement | null) => {
      localRow.current = el;
    },
    onNavigate: (to: "first" | "last") => moveFocus(to === "first" ? 0 : hosts.length - 1),
  };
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
    "data-cut": p.clip?.isCut({ host: h.id }) || undefined,
    "aria-description": p.clip?.isCut({ host: h.id }) ? CUT_DESC : undefined,
    draggable: true,
    onClick: (e: MouseEvent) => onClick(e, i),
    onDoubleClick: (e: MouseEvent) => {
      if (!(e.target instanceof Element && e.target.closest("input, button"))) p.onOpen(h.id);
    },
    onKeyDown: (e: KeyboardEvent) => onKey(e, i),
    onContextMenu: (e: MouseEvent) => {
      if (viaBackdrop(e)) return;
      e.preventDefault();
      claimMenu(`host:${h.id}`, closeMenu);
      setMenuAt({ x: e.clientX, y: e.clientY });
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
  // The OS glyph before the name ("?" until detected); the state badge only while connected or connecting.
  const dot = (h: HostSummary) => {
    const os = osCache[h.id];
    const state = connected.has(h.id) ? "up" : connecting.has(h.id) ? "connecting" : undefined;
    const name = os ? osName(os) : "OS not detected yet";
    return (
      <OsMark
        glyph={osGlyph(os ?? null)}
        label={state ? `${name}, ${STATUS_LABEL[state].toLowerCase()}` : name}
        state={state}
      />
    );
  };
  const tunnels = (h: HostSummary) => {
    const n = running[h.id];
    return n ? (
      <span className="tun-count" title={`${n} ${n === 1 ? "tunnel" : "tunnels"} running`}>
        ⇄ {n}
      </span>
    ) : null;
  };
  const osText = (h: HostSummary) => {
    const os = osCache[h.id];
    return os ? osName(os) : "Not detected yet";
  };
  const tags = (h: HostSummary) =>
    h.tags.map((t) => (
      <span key={t} className="tag">
        #{t}
      </span>
    ));
  const actions = (h: HostSummary) => (
    <Menu.Root
      open={menuFor === h.id}
      onOpenChange={(o) => {
        if (o) {
          claimMenu(`host:${h.id}`, closeMenu);
          setMenuAt(null);
        } else releaseMenu(`host:${h.id}`);
        setMenuFor(o ? h.id : null);
      }}
    >
      <Menu.Trigger
        ref={(el: HTMLButtonElement | null) => {
          triggers.current[h.id] = el;
        }}
        className="ibtn"
        aria-label={`Actions for ${h.label}`}
        title={`Actions for ${h.label}`}
        onClick={(e) => e.stopPropagation()}
      >
        <Icon name="more" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner
          className="menu-pos"
          anchor={menuAt ? { getBoundingClientRect: () => new DOMRect(menuAt.x, menuAt.y, 0, 0) } : undefined}
          align={menuAt ? "start" : "end"}
          sideOffset={menuAt ? 2 : 4}
          collisionPadding={menuAt ? 4 : 0}
        >
          {/* Back to ⋯ on close, also when the row's context menu opened it. */}
          <Menu.Popup
            className="menu"
            finalFocus={() => (menuReplaced(`host:${h.id}`) ? false : (triggers.current[h.id] ?? true))}
          >
            <Menu.Item className="menu-item" onClick={() => p.onOpen(h.id)}>
              Connect
            </Menu.Item>
            <Menu.Item className="menu-item" onClick={() => p.onEdit(h.id)}>
              Edit
            </Menu.Item>
            <Menu.Item className="menu-item" onClick={() => p.onDuplicate(h.id)}>
              Duplicate
            </Menu.Item>
            {p.clip && (
              <ClipItems
                className="menu-item"
                what={sel.has(h.id) && sel.size > 1 ? `${sel.size} hosts` : undefined}
                onCut={() => p.clip?.cut({ hosts: picked(h.id), folders: [] })}
                onCopy={() => p.clip?.copy({ hosts: picked(h.id), folders: [] })}
                onPaste={
                  pasteShown(p.clip.clip, { folder: h.folder, host: h.id }) ? () => p.clip?.paste(h.folder) : undefined
                }
              />
            )}
            <Menu.Item className="menu-item" onClick={() => browseFiles(h.id, h.label)}>
              Browse files
            </Menu.Item>
            <Menu.Separator className="menu-sep" />
            <Menu.Item className="menu-item danger" onClick={() => p.onDelete(h.id)}>
              Delete
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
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
                <Icon name="play" />
                Connect all
              </button>
              {/* P67: play already means Connect on this bar, so Run snippet… is text. */}
              <button className="btn btn-sm" onClick={() => openRunDialog(selected)}>
                Run snippet…
              </button>
              <IconButton icon="add" label="Add tag" onClick={() => p.onAddTag(selected)} />
              <button className="btn btn-sm" onClick={() => p.onExport(selected)}>
                Export to ssh_config…
              </button>
              <button className="btn btn-sm" onClick={() => select(new Set(), current)}>
                Clear
              </button>
            </div>
          )}
        </div>
      </div>
      {hosts.length === 0 && !p.local ? (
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
              <th>OS</th>
              <th>Tags</th>
              <th>
                <span className="sr">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {p.local && <LocalRow view="list" {...local} />}
            {hosts.map((h, i) => (
              <tr key={h.id} {...rowProps(h, i)}>
                <td>{check(h)}</td>
                <td>
                  <span className="ht-name">
                    {dot(h)}
                    {/* A long name ends in an ellipsis; the title shows it whole. */}
                    <span className="ht-label" title={h.label}>
                      {h.label}
                    </span>
                    {tunnels(h)}
                  </span>
                </td>
                <td className="mono ht-route">{route(h)}</td>
                <td className="dim">{osText(h)}</td>
                <td>{tags(h)}</td>
                <td className="ht-act">{actions(h)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <div role="grid" aria-label="Hosts" aria-multiselectable="true" className="ht-grid">
          {p.local && <LocalRow view="grid" {...local} />}
          {hosts.map((h, i) => (
            <div key={h.id} className="tile" {...rowProps(h, i)}>
              <div role="gridcell" className="tile-top">
                {check(h)}
                {dot(h)}
                <span className="ht-name">
                  {h.label}
                  {tunnels(h)}
                </span>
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
      {/* Under This device, an empty listing still says so. */}
      {hosts.length === 0 && p.local && <p className="empty">No hosts here.</p>}
    </div>
  );
}
