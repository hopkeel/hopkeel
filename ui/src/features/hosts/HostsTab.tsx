import { useEffect, useMemo, useRef, useState } from "react";
import { useShallow } from "zustand/shallow";
import { commands, type ViewForm } from "../../bindings";
import { bulk, mutate, useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { onOpenEditor, requestEditor } from "../../state/ui";
import { Rail } from "../rail/Rail";
import { Confirm, Modal } from "./common";
import { FolderTree, moveFolderTo, selKey, within, type Sel } from "./FolderTree";
import { splitPath } from "./HostEditor";
import { HostTable } from "./HostTable";
import { ExportDialog } from "./ExportDialog";
import { ImportDialog } from "./ImportDialog";
import { LoadErrorsBanner } from "./LoadErrorsBanner";
import { ViewEditor } from "./ViewEditor";
import { matchesView, parseViewQuery } from "./viewQuery";
import "./hosts.css";
import { useRuns } from "../snippets/runs";
import { Icon, IconButton } from "../../app/icons";

type Dlg =
  | { k: "view"; view: ViewForm | null }
  | { k: "import" }
  | { k: "export"; ids: string[] }
  | { k: "move"; ids: string[] }
  | { k: "tag"; ids: string[] }
  | { k: "delete"; id: string }
  | { k: "newfolder" }
  | { k: "movefolder" };

/** One text field and a submit; for Move to…, Add tag and New folder. */
function Ask({
  title,
  label,
  options,
  action,
  onSubmit,
  onClose,
}: {
  title: string;
  label: string;
  options?: string[];
  action: string;
  onSubmit: (v: string) => Promise<string | null>;
  onClose: () => void;
}) {
  const [v, setV] = useState("");
  const [err, setErr] = useState<string | null>(null);
  return (
    <Modal title={title} onClose={onClose}>
      <form
        className="editor"
        onSubmit={async (e) => {
          e.preventDefault();
          const r = await onSubmit(v.trim());
          if (r) setErr(r);
          else onClose();
        }}
      >
        <label>
          {label}
          <input autoFocus value={v} list={options && "ask-options"} onChange={(e) => setV(e.target.value)} />
        </label>
        {options && (
          <datalist id="ask-options">
            {options.map((o) => (
              // oxlint-disable-next-line jsx-a11y/control-has-associated-label -- a datalist option is named by its value
              <option key={o} value={o} />
            ))}
          </datalist>
        )}
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary">
            {action}
          </button>
        </div>
      </form>
    </Modal>
  );
}

type Sessions = Readonly<ReturnType<typeof useSessions.getState>["sessions"]>;
const hostsIn = (sessions: Sessions, state: "up" | "connecting") =>
  Object.values(sessions).flatMap((s) => (s.state === state && s.hostId ? [s.hostId] : []));
/** Ids of hosts with a live session. */
const connectedHosts = (sessions: Sessions) => hostsIn(sessions, "up");

// Stable so the editors, which reload when `folder` changes, do not reload on every render.
const ROOT: string[] = [];

export function HostsTab({ onOpenTool }: { onOpenTool: (id: string) => void }) {
  const hosts = useHosts((s) => s.hosts);
  const views = useHosts((s) => s.views);
  const recent = useHosts((s) => s.recent);
  const vault = useHosts((s) => s.vault);
  const error = useHosts((s) => s.error);
  const refresh = useHosts((s) => s.refresh);
  // Only the connected host ids: progress and warnings of a session never re-render the list (P-02).
  const connectedIds = useSessions(useShallow((s) => connectedHosts(s.sessions)));
  const connectingIds = useSessions(useShallow((s) => hostsIn(s.sessions, "connecting")));
  const [sel, setSel] = useState<Sel>({ kind: "folder", path: [] });
  const [view, setView] = useState<"list" | "grid">("list");
  const [filter, setFilter] = useState("");
  const [extraFolders, setExtraFolders] = useState<string[][]>([]);
  const [picked, setPicked] = useState<{ sel: readonly string[]; current: string | null }>({ sel: [], current: null });
  const [dlg, setDlg] = useState<Dlg | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  // The palette's New host and Import open here; a new host goes in the folder open in this tab.
  const pathNow = useRef<string[]>(ROOT);
  useEffect(
    () =>
      onOpenEditor((kind, id) => {
        // An existing host loads its own folder, so its target is ROOT, as from the list (no needless discard ask).
        if (kind === "host") requestEditor({ kind: "host", id: id ?? null, folder: id ? ROOT : pathNow.current });
        else if (kind === "tunnels" && id) requestEditor({ kind: "host", id, folder: ROOT, section: "tunnels" });
        else if (kind === "import") setDlg({ k: "import" });
        else if (kind === "export") {
          // The checked hosts, which the Hosts tab mirrors into `useRuns` (as for "Run on selected hosts…").
          const ids = useRuns.getState().selected;
          if (ids.length) setDlg({ k: "export", ids: [...ids] });
        }
      }),
    [],
  );

  const connected = useMemo(() => new Set(connectedIds), [connectedIds]);
  const connecting = useMemo(() => new Set(connectingIds), [connectingIds]);
  // Recent changes when a session opens or goes up (the backend records it when connect returns), so reload then.
  useEffect(() => {
    refresh();
    return useSessions.subscribe((s, prev) => {
      const changed =
        Object.keys(s.sessions).length !== Object.keys(prev.sessions).length ||
        connectedHosts(s.sessions).length !== connectedHosts(prev.sessions).length;
      if (changed) refresh();
    });
  }, [refresh]);
  const vaultName = vault?.name;
  const viewForm = sel.kind === "view" ? views.find((v) => v.id === sel.id) : undefined;
  const listed = useMemo(() => {
    const ctx = { connected, vault: vaultName };
    let base = hosts;
    if (sel.kind === "recent") base = recent.flatMap((id) => hosts.find((h) => h.id === id) ?? []);
    else if (sel.kind === "connected") base = hosts.filter((h) => connected.has(h.id));
    else if (sel.kind === "view")
      base = viewForm ? hosts.filter((h) => matchesView(h, parseViewQuery(viewForm.query), ctx)) : [];
    else base = hosts.filter((h) => sel.path.every((s, i) => h.folder[i] === s));
    const q = parseViewQuery(filter);
    return base.filter((h) => matchesView(h, q, ctx));
  }, [hosts, recent, connected, sel, viewForm, filter, vaultName]);

  // Forget what the table forgets, adjusted during render: a new folder or view remounts it (keyed main),
  // and a changed listing prunes it to the hosts still listed.
  const listKey = listed.map((h) => h.id).join();
  const [seenList, setSeenList] = useState({ view: selKey(sel), list: listKey });
  if (seenList.view !== selKey(sel) || seenList.list !== listKey) {
    const listedIds = new Set(listed.map((h) => h.id));
    setSeenList({ view: selKey(sel), list: listKey });
    setPicked((p) =>
      seenList.view !== selKey(sel)
        ? { sel: [], current: null }
        : {
            sel: p.sel.filter((id) => listedIds.has(id)),
            current: p.current && listedIds.has(p.current) ? p.current : null,
          },
    );
  }
  // The palette's "Run on selected hosts…" acts on exactly what is checked here, pruned as above.
  useEffect(() => {
    useRuns.setState({ selected: picked.sel });
    return () => useRuns.setState({ selected: [] });
  }, [picked.sel]);
  // The rail's host: the one checked host, else the current row.
  const railIds = picked.sel.length ? picked.sel : picked.current ? [picked.current] : [];
  const open = (id: string) => useSessions.getState().open({ hostId: id }, hosts.find((h) => h.id === id)?.label);
  const path = sel.kind === "folder" ? sel.path : ROOT;
  useEffect(() => {
    pathNow.current = path;
  }, [path]);
  const allFolders = [...new Set([...hosts.map((h) => h.folder.join("/")), ...extraFolders.map((f) => f.join("/"))])]
    .filter(Boolean)
    .sort();
  const title =
    sel.kind === "recent"
      ? "Recent"
      : sel.kind === "connected"
        ? "Connected"
        : sel.kind === "view"
          ? (viewForm?.label ?? "View")
          : null;

  // The folder open in the tab moved (or sits inside one that did): follow it to its new path.
  function follow(from: string[], to: string[]) {
    // Folders that exist only in the tab (no host or file yet) move with it.
    setExtraFolders((xs) => xs.map((x) => (within(x, from) ? [...to, ...x.slice(from.length)] : x)));
    setSel((s) =>
      s.kind === "folder" && from.every((x, i) => s.path[i] === x)
        ? { kind: "folder", path: [...to, ...s.path.slice(from.length)] }
        : s,
    );
  }

  async function duplicate(id: string) {
    setErr(
      await mutate(async () => {
        const h = await commands.getHost(id);
        await commands.saveHost({ ...h, id: null, label: `${h.label} copy` });
      }),
    );
  }

  return (
    <div className="hosts-tab">
      <FolderTree
        sel={sel}
        onSelect={(s) => {
          setSel(s);
          setErr(null);
        }}
        connectedCount={connected.size}
        extraFolders={extraFolders}
        onNewView={() => setDlg({ k: "view", view: null })}
        onOpenKeychain={() => onOpenTool("tool:keychain")}
        onError={setNotice}
        onFolderMoved={follow}
      />
      <main className="hosts-main canvas fade-in" key={selKey(sel)} aria-label="Hosts list">
        <LoadErrorsBanner />
        <header className="hosts-head">
          <nav aria-label="Breadcrumb" className="crumbs">
            {title ? (
              <span aria-current="page">{title}</span>
            ) : (
              <>
                <button
                  className="link-btn"
                  onClick={() => setSel({ kind: "folder", path: [] })}
                  aria-current={path.length === 0 ? "page" : undefined}
                >
                  {vault?.name ?? "Vault"}
                </button>
                {path.map((seg, i) => (
                  <span key={i}>
                    {" "}
                    ›{" "}
                    <button
                      className="link-btn"
                      aria-current={i === path.length - 1 ? "page" : undefined}
                      onClick={() => setSel({ kind: "folder", path: path.slice(0, i + 1) })}
                    >
                      {seg}
                    </button>
                  </span>
                ))}
              </>
            )}
          </nav>
          <div className="toolbar" role="toolbar" aria-label="Hosts actions">
            <div className="seg" role="group" aria-label="Layout">
              <IconButton icon="list" label="List" aria-pressed={view === "list"} onClick={() => setView("list")} />
              <IconButton icon="grid" label="Grid" aria-pressed={view === "grid"} onClick={() => setView("grid")} />
            </div>
            {sel.kind === "folder" && path.length > 0 && (
              <>
                <IconButton
                  icon="settings"
                  label="Folder settings"
                  onClick={() => requestEditor({ kind: "folder", folder: path })}
                />
                <button className="btn btn-sm" onClick={() => setDlg({ k: "movefolder" })}>
                  Move folder…
                </button>
              </>
            )}
            {sel.kind === "view" && viewForm && (
              <IconButton icon="edit" label="Edit view" onClick={() => setDlg({ k: "view", view: viewForm })} />
            )}
            <button className="btn btn-sm" onClick={() => setDlg({ k: "import" })}>
              Import
            </button>
            <IconButton icon="add" label="New folder" onClick={() => setDlg({ k: "newfolder" })} />
            <button
              className="btn btn-sm btn-primary"
              onClick={() => requestEditor({ kind: "host", id: null, folder: path })}
            >
              <Icon name="add" />
              New host
            </button>
          </div>
        </header>
        <input
          type="search"
          className="filter"
          aria-label="Filter hosts"
          placeholder="Filter: words, #tag, folder:path, is:connected"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
        {(err || error) && (
          <p role="alert" className="err">
            {err ?? error}
          </p>
        )}
        {notice && (
          <p role="status" className="banner">
            {notice} <IconButton icon="close" label="Dismiss notice" onClick={() => setNotice(null)} />
          </p>
        )}
        <HostTable
          hosts={listed}
          // This device is fixed on top of the whole list (the vault root), filtered or not.
          local={sel.kind === "folder" && sel.path.length === 0}
          onSelectionChange={(ids, current) => setPicked({ sel: ids, current })}
          view={view}
          connected={connected}
          connecting={connecting}
          onOpen={open}
          onEdit={(id) => requestEditor({ kind: "host", id, folder: ROOT })}
          onDuplicate={duplicate}
          onMove={(ids) => setDlg({ k: "move", ids })}
          onAddTag={(ids) => setDlg({ k: "tag", ids })}
          onExport={(ids) => setDlg({ k: "export", ids })}
          onDelete={(id) => setDlg({ k: "delete", id })}
        />
        <p className="hint dim small">
          Double-click or Enter to connect · drag rows onto a folder to move them · right-click or ⋯ for more
        </p>
      </main>
      <Rail tabId="hosts" hostId={railIds.length === 1 ? (railIds[0] ?? null) : null} />

      {dlg?.k === "view" && (
        <ViewEditor
          view={dlg.view}
          connected={connected}
          onClose={() => setDlg(null)}
          onSaved={(id) => setSel(id ? { kind: "view", id } : { kind: "folder", path: [] })}
        />
      )}
      {dlg?.k === "import" && <ImportDialog onClose={() => setDlg(null)} />}
      {dlg?.k === "export" && <ExportDialog ids={dlg.ids} onClose={() => setDlg(null)} />}
      {dlg?.k === "move" && (
        <Ask
          title={`Move ${dlg.ids.length} ${dlg.ids.length === 1 ? "host" : "hosts"}`}
          label="Folder (blank for the top level)"
          options={allFolders}
          action="Move"
          onClose={() => setDlg(null)}
          onSubmit={async (v) => {
            setNotice(await bulk(dlg.ids, (id) => commands.moveHost(id, splitPath(v))));
            return null;
          }}
        />
      )}
      {dlg?.k === "movefolder" && (
        <Ask
          title={`Move ${path.join("/")}`}
          label="Into folder (blank for the top level)"
          options={allFolders.filter((f) => {
            const p = splitPath(f);
            // Not the folder itself, inside it, or where it already is.
            return !within(p, path) && p.join("/") !== path.slice(0, -1).join("/");
          })}
          action="Move"
          onClose={() => setDlg(null)}
          onSubmit={async (v) => {
            const r = await moveFolderTo(path, splitPath(v));
            if (!r.to) return r.msg;
            follow(path, r.to);
            setNotice(r.msg);
            return null;
          }}
        />
      )}
      {dlg?.k === "tag" && (
        <Ask
          title="Add tag"
          label="Tag"
          action="Add tag"
          onClose={() => setDlg(null)}
          onSubmit={async (v) => {
            const tag = v.replace(/^#/, "");
            if (!tag) return "Enter a tag.";
            setNotice(
              await bulk(dlg.ids, async (id) => {
                const h = await commands.getHost(id);
                if (!h.tags.includes(tag)) await commands.saveHost({ ...h, tags: [...h.tags, tag] });
              }),
            );
            return null;
          }}
        />
      )}
      {dlg?.k === "newfolder" && (
        <Ask
          title="New folder"
          label={`Name, inside ${path.join("/") || vault?.name || "the vault"}`}
          action="Create"
          onClose={() => setDlg(null)}
          onSubmit={async (v) => {
            const p = path.concat(splitPath(v));
            if (p.length === path.length) return "Enter a name.";
            // Client-side until a host or folder settings are saved in it.
            setExtraFolders((x) => [...x, p]);
            setSel({ kind: "folder", path: p });
            return null;
          }}
        />
      )}
      {dlg?.k === "delete" && (
        <Confirm
          title={`Delete ${hosts.find((h) => h.id === dlg.id)?.label ?? "host"}?`}
          body="The host is removed from the vault. Hosts that jump through it will fail to connect."
          action="Delete host"
          onClose={() => setDlg(null)}
          onConfirm={() => mutate(() => commands.deleteHost(dlg.id))}
        />
      )}
    </div>
  );
}
