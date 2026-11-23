import { useEffect, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import type { HostSummary } from "../../bindings";
import { viaBackdrop } from "../../app/menus";
import { copyText } from "../../app/clipboard";
import { ItemMenu, useItemMenu, type MenuItem } from "../../app/ItemMenu";
import { OS_DROP_ATTR } from "../../app/platform";
import { STATUS_LABEL } from "../../app/tabInfo";
import { deleteBlock, useAdminOnlyProbes, useHosts } from "../../state/hosts";
import { browseFiles } from "../files/register";
import { LocalRow } from "../local/LocalRow";
import { useOsCache } from "../os/osCache";
import { osGlyph, osName } from "../os/osGlyph";
import { OsMark } from "../os/OsGlyph";
import { useShallow } from "zustand/shallow";
import { runningByHost, useTunnels } from "../tunnels/store";
import { openRunDialog } from "../snippets/runs";
import { Icon, IconButton } from "../../app/icons";
import { InfoTip } from "../../app/InfoTip";
import { useConflicts } from "../vaults/conflicts/store";
import { CUT_DESC, clipItems, clipKey, type HostClipboard } from "./clipboard";
import { FolderRow, type SubFolders } from "./FolderRow";

type Props = {
  hosts: HostSummary[];
  view: "list" | "grid";
  connected: Set<string>;
  /** Hosts with a session still connecting: their OS glyph carries the connecting badge. */
  connecting?: ReadonlySet<string>;
  onOpen: (id: string) => void;
  onEdit: (id: string) => void;
  onDuplicate: (id: string) => void;
  /** The hosts to delete: the selection when the row is in it, else the row. */
  onDelete: (ids: string[]) => void;
  onAddTag: (ids: string[]) => void;
  onExport: (ids: string[]) => void;
  /** Show the built-in "This device" row above the hosts (focus index -1). */
  local?: boolean;
  /** Called from the handlers that change the selection: the checked ids and the last row clicked or arrowed to.
   * The parent prunes both against `hosts`, as the table does when the listing changes. */
  onSelectionChange?: (sel: readonly string[], current: string | null) => void;
  /** Cut / Copy / Paste of hosts (row menu and Cmd/Ctrl+X/C/V). */
  clip?: HostClipboard;
  /** The open folder's subfolders, as rows above the hosts (below This device). */
  folders?: SubFolders;
  /** Focus the tab-stop row once mounted: the listing was opened from a folder row of the list before it. */
  autoFocus?: boolean;
  /** The vault a host is on its way to (a move whose copy waits to be sent; owner R3 review R1-5), else null. */
  movingTo?: (h: HostSummary) => string | null;
};

/** Marks drags that carry host rows; anything else (a file from the OS) is external. */
export const HOST_MIME = "application/x-hopkeel-hosts";
/** Marks drags that carry a folder (its path as JSON). */
export const FOLDER_MIME = "application/x-hopkeel-folder";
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

/** The badge's name and its tooltip's heading. */
export const UNVERIFIED = "Unverified change waiting";

export const route = (h: HostSummary) => [...h.chain_labels, h.hostname].join(" › ");

const NONE: ReadonlySet<string> = new Set();

export function HostTable(p: Props) {
  const { hosts, view, connected, connecting = NONE, onSelectionChange } = p;
  const vaults = useHosts((s) => s.vaults);
  const osCache = useOsCache((s) => s.entries);
  const running = useTunnels(useShallow((s) => runningByHost(s.rows)));
  const byVault = useConflicts((s) => s.byVault);
  const conflicted = new Set(Object.values(byVault).flatMap((l) => l.flatMap((c) => (c.host_id ? [c.host_id] : []))));
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [focus, setFocus] = useState(0);
  /** The last row clicked or arrowed to; drives the details panel when nothing is selected. */
  const [current, setCurrent] = useState<string | null>(null);
  // One item list per row renders both its ⋯ menu and its context menu (A-09).
  const menu = useItemMenu();
  const anchor = useRef(0);
  const rows = useRef<(HTMLElement | null)[]>([]);
  // The rows above the hosts (This device, then the subfolders) take focus indices -n to -1.
  const pre = useRef<(HTMLElement | null)[]>([]);
  const subs = p.folders?.list ?? [];
  const np = (p.local ? 1 : 0) + subs.length;
  const first = -np;
  // The tab stop, kept on a row that exists however the rows above the hosts or the hosts change.
  const stop = Math.max(first, Math.min(focus, Math.max(hosts.length - 1, first)));
  const preTab = (i: number) => (i === stop ? 0 : -1);
  // A focused row that goes away (deleted, opened, filtered out) leaves focus on the page: it goes to the tab stop.
  const refocus = useRef(!!p.autoFocus);
  const keep = (which: "pre" | "rows", i: number) => (el: HTMLElement | null) => {
    const list = which === "pre" ? pre : rows;
    const was = list.current[i];
    if (!el && was && was === document.activeElement) refocus.current = true;
    list.current[i] = el;
  };
  useEffect(() => {
    if (!refocus.current) return;
    refocus.current = false;
    // A row merely re-rendered keeps its focus; only a lost one is moved.
    if (document.activeElement && document.activeElement !== document.body) return;
    (stop < 0 ? pre.current[stop + np] : rows.current[stop])?.focus();
  });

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
    if (j < 0) return pre.current[j + np]?.focus();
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
    if (id === undefined || menu.onKey(id, e)) return;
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
    } else if (e.key === "Escape" && p.clip?.clip && menu.openFor === null) {
      e.preventDefault();
      p.clip.clear();
    } else if (e.key === "Enter") {
      e.preventDefault();
      p.onOpen(id);
    } else if (e.key === "Delete") {
      e.preventDefault();
      p.onDelete(picked(id));
    } else if (e.key === " ") {
      e.preventDefault();
      anchor.current = i;
      select(toggled(id), current);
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
  // The admin-only rule, judged by core for what the open menu would delete (re-review N3).
  const menuHost = menu.openFor ? hosts.find((x) => x.id === menu.openFor) : undefined;
  const delWhy =
    useAdminOnlyProbes(menuHost?.vault_id, menuHost ? [{ type: "DeleteHosts", ids: picked(menuHost.id) }] : [])[0] ??
    null;
  // The row is the grid's tab stop when focused there, or when there is no host row to hold it.
  const local = {
    tabIndex: preTab(first),
    rowRef: keep("pre", 0),
    onNavigate: (to: "first" | "last") => moveFocus(to === "first" ? first + 1 : hosts.length - 1),
  };
  const { folders } = p;
  const subRows = (v: "list" | "grid") =>
    folders &&
    subs.map((f, k) => {
      const i = first + (p.local ? 1 : 0) + k;
      return (
        <FolderRow
          key={f.name}
          view={v}
          folder={f}
          folders={folders}
          tabIndex={preTab(i)}
          rowRef={keep("pre", i + np)}
          onNavigate={(to) => moveFocus(to === "first" ? first : to === "last" ? hosts.length - 1 : i + to)}
          onCurrent={() => setFocus(i)}
        />
      );
    });
  const rowProps = (h: HostSummary, i: number) => ({
    role: "row",
    ref: keep("rows", i),
    "aria-label": `${h.label}, ${route(h)}${conflicted.has(h.id) ? ", conflict waits" : ""}${h.unverified_change ? `, ${UNVERIFIED.toLowerCase()}` : ""}${p.movingTo?.(h) ? `, moving to ${p.movingTo(h)}` : ""}`,
    "data-host": h.id,
    "aria-selected": sel.has(h.id),
    // The rail's host when nothing is checked: drawn like a selected row.
    "aria-current": (!sel.size && current === h.id) || undefined,
    tabIndex: i === stop ? 0 : -1,
    "data-cut": p.clip?.isCut({ host: h.id }) || undefined,
    "aria-description": p.clip?.isCut({ host: h.id }) ? CUT_DESC : undefined,
    draggable: true,
    onClick: (e: MouseEvent) => onClick(e, i),
    onDoubleClick: (e: MouseEvent) => {
      if (!(e.target instanceof Element && e.target.closest("input, button"))) p.onOpen(h.id);
    },
    onKeyDown: (e: KeyboardEvent) => onKey(e, i),
    onContextMenu: (e: MouseEvent<HTMLElement>) => {
      if (viaBackdrop(e)) return;
      // A-09: the row right-clicked becomes the current row first, as a click makes it.
      setFocus(i);
      select(sel, h.id);
      menu.onContextMenu(h.id)(e);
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
  const moving = (h: HostSummary) => {
    const to = p.movingTo?.(h);
    return to ? <span className="dim small ht-moving">Moving to {to}</span> : null;
  };
  const conflict = (h: HostSummary) =>
    conflicted.has(h.id) ? (
      <span className="ht-conflict" role="img" aria-label="Conflict" title="Conflict: resolve to sync">
        <Icon name="warn" />
      </span>
    ) : null;
  // An unverified change waits for review (board M3Signing): the shield, its tooltip on hover and focus.
  const unverified = (h: HostSummary) =>
    h.unverified_change ? (
      <InfoTip label={UNVERIFIED} icon="shieldAlert" className="ht-unv" stopClick>
        {h.unverified_change}
      </InfoTip>
    ) : null;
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
  /** The row's actions, for its ⋯ menu and its context menu alike. */
  const items = (h: HostSummary): MenuItem[] => {
    const many = sel.has(h.id) && sel.size > 1;
    const clip = p.clip;
    return [
      { id: "connect", label: "Connect", kbd: "Enter", keys: "Enter", onClick: () => p.onOpen(h.id) },
      { id: "edit", label: "Edit…", onClick: () => p.onEdit(h.id) },
      { id: "duplicate", label: "Duplicate", onClick: () => p.onDuplicate(h.id) },
      ...(clip
        ? clipItems({
            what: many ? `${sel.size} hosts` : undefined,
            onCut: () => clip.cut({ hosts: picked(h.id), folders: [] }),
            onCopy: () => clip.copy({ hosts: picked(h.id), folders: [] }),
            onPaste: clip.canPaste({ folder: h.folder, host: h.id }) ? () => void clip.paste(h.folder) : undefined,
            onSend: (mode) => clip.send(mode, { hosts: picked(h.id), folders: [] }),
          })
        : []),
      { id: "files", label: "Browse files", onClick: () => browseFiles(h.id, h.label) },
      // M3-R22: a link that opens this host's connect confirm; it carries the two ids, nothing else.
      {
        id: "link",
        label: "Copy link",
        onClick: () => void copyText(`hopkeel://connect/${h.vault_id}/${h.id}`).catch(() => {}),
      },
      {
        id: "delete",
        label: many ? `Delete ${sel.size} hosts…` : "Delete…",
        kbd: "Del",
        keys: "Delete",
        danger: true,
        sep: true,
        disabled:
          deleteBlock(
            vaults,
            hosts.filter((x) => picked(h.id).includes(x.id)),
          ) ??
          (menu.openFor === h.id ? delWhy : null) ??
          undefined,
        onClick: () => p.onDelete(picked(h.id)),
      },
    ];
  };
  const actions = (h: HostSummary) => (
    <ItemMenu m={menu} id={h.id} items={items(h)} label={`Actions for ${h.label}`} stopClick />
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
      {hosts.length === 0 && np === 0 ? (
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
            {subRows("list")}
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
                    {moving(h)}
                    {conflict(h)}
                    {unverified(h)}
                    {tunnels(h)}
                  </span>
                </td>
                <td className="mono ht-route">{route(h)}</td>
                <td className="dim ht-os">{osText(h)}</td>
                <td>{tags(h)}</td>
                <td className="ht-act">{actions(h)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <div role="grid" aria-label="Hosts" aria-multiselectable="true" className="ht-grid">
          {p.local && <LocalRow view="grid" {...local} />}
          {subRows("grid")}
          {hosts.map((h, i) => (
            <div key={h.id} className="tile" {...rowProps(h, i)}>
              <div role="gridcell" className="tile-top">
                {check(h)}
                {dot(h)}
                <span className="ht-name">
                  {h.label}
                  {moving(h)}
                  {conflict(h)}
                  {unverified(h)}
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
      {hosts.length === 0 && np > 0 && (
        <p className="empty">{subs.length ? "No hosts directly in this folder." : "No hosts here."}</p>
      )}
    </div>
  );
}
