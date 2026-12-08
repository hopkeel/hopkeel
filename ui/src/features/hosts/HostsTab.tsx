import { openAction, RemoteFolder, useRemotePick } from "../remote/RemoteFolder";
import { useRemote } from "../remote/store";
import { useEffect, useMemo, useRef, useState } from "react";
import { useShallow } from "zustand/shallow";
import { commands, type HostSummary, type ViewForm } from "../../bindings";
import {
  attempt,
  settle,
  createVaultId,
  inVault,
  mutate,
  personalVaultId,
  teamIds,
  useCreateVault,
  useHosts,
} from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { names, outcome, partly, toast } from "../../app/toast";
import { editorFolderDeleted, onOpenEditor, requestEditor } from "../../state/ui";
import { isAppError } from "../../app/guards";
import { Rail } from "../rail/Rail";
import { Confirm, Modal, SavedIn } from "./common";
import { dropOn, FolderTree, selKey, type ExtraFolder, type Sel } from "./FolderTree";
import { hostsMayLand, renameFolderTo, takesDrops, within } from "./moves";
import { useClipActions, useHostClipboard, type CopyMove } from "./clipboard";
import { CopyMoveDialog } from "./CopyMoveDialog";
import { CopyMoveResult, type CopyMoveDone } from "./CopyMoveResult";
import { movesHost, useMoves, waitingMove } from "../../state/moves";
import { splitPath } from "./HostEditor";
import { useFolderNameCheck } from "./useFolderNameCheck";
import { HostTable } from "./HostTable";
import { subFolders, type SubFolders } from "./FolderRow";
import { treeItems, type FolderActions } from "./TreeMenu";
import { ExportDialog } from "./ExportDialog";
import { onShowInHosts, onShowServerInHosts } from "./reveal";
import { ImportDialog } from "./ImportDialog";
import { LoadErrorsBanner } from "./LoadErrorsBanner";
import { ViewEditor } from "./ViewEditor";
import { NewMenu } from "./NewMenu";
import { matchesView, parseViewQuery } from "./viewQuery";
import "./hosts.css";
import { useRuns } from "../snippets/runs";
import { IconButton } from "../../app/icons";
import { openVault, showVault } from "../vaults/store";
import { Segmented } from "../../app/Segmented";
import { Callout } from "../../app/Callout";

type Dlg =
  | { k: "view"; view: ViewForm | null }
  | { k: "import" }
  | { k: "export"; ids: string[] }
  | { k: "tag"; ids: string[] }
  | { k: "delete"; ids: string[] }
  | { k: "newfolder"; parent: string[]; vault?: string }
  /** `fromList`: asked from a folder row of the list, so focus goes back to the list (that row may be gone). */
  | { k: "delfolder"; path: string[]; vault?: string; fromList?: boolean };

/** One text field and a submit; for Add tag and New folder. */
function Ask({
  title,
  label,
  action,
  folderIn,
  vaultId,
  onSubmit,
  onClose,
}: {
  title: string;
  label: string;
  action: string;
  /** The parent of a new folder (`a/b` nests): core's reason for refusing it shows as the user types. */
  folderIn?: readonly string[];
  /** The team vault the folder goes in (absent: personal). */
  vaultId?: string;
  onSubmit: (v: string) => Promise<string | null>;
  onClose: () => void;
}) {
  const [v, setV] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const why = useFolderNameCheck(folderIn ? splitPath(v) : [], folderIn, vaultId);
  const personal = useHosts((s) => s.vault?.id ?? null);
  const shown = err ?? why;
  return (
    <Modal title={title} onClose={onClose}>
      {/* A new folder says where it goes, first, like every create (owner R2); no vault picker. */}
      {folderIn && <SavedIn id={vaultId ?? personal} />}
      <form
        className="editor"
        onSubmit={async (e) => {
          e.preventDefault();
          if (why) return setErr(why);
          const r = await onSubmit(v.trim());
          if (r) setErr(r);
          else onClose();
        }}
      >
        <label>
          {label}
          <input
            autoFocus
            value={v}
            aria-invalid={shown ? true : undefined}
            aria-describedby={shown ? "ask-err" : undefined}
            onChange={(e) => {
              setV(e.target.value);
              setErr(null);
            }}
          />
        </label>
        {shown && (
          <p id="ask-err" role="alert" className="err">
            {shown}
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

/** The delete-folder confirm: what goes, and (as a host delete warns) the hosts outside it that jump through it. */
function deleteFolderBody(hosts: readonly HostSummary[], path: string[]) {
  const inside = new Set(hosts.filter((h) => within(h.folder, path)).map((h) => h.id));
  const jumpers = hosts.filter((h) => !inside.has(h.id) && h.chain_ids.some((j) => inside.has(j))).length;
  const n = inside.size;
  const gone = `${n ? `Its ${n} ${n === 1 ? "host" : "hosts"}, the` : "The"} folders inside it, their folder settings and tunnels are removed from the vault.`;
  if (!jumpers) return gone;
  return jumpers === 1
    ? `${gone} 1 host outside this folder jumps through a host in it; it will fail to connect.`
    : `${gone} ${jumpers} hosts outside this folder jump through hosts in it; they will fail to connect.`;
}

// Stable so the editors, which reload when `folder` changes, do not reload on every render.
const ROOT: string[] = [];

export function HostsTab({ onOpenTool }: { onOpenTool: (id: string) => void }) {
  const hosts = useHosts((s) => s.hosts);
  const vaults = useHosts((s) => s.vaults);
  const views = useHosts((s) => s.views);
  const recent = useHosts((s) => s.recent);
  const vault = useHosts((s) => s.vault);
  const error = useHosts((s) => s.error);
  const refresh = useHosts((s) => s.refresh);
  // Only the connected host ids: progress and warnings of a session never re-render the list (P-02).
  const connectedIds = useSessions(useShallow((s) => connectedHosts(s.sessions)));
  const connectingIds = useSessions(useShallow((s) => hostsIn(s.sessions, "connecting")));
  // One vault in view: the vault tab's (null: personal). Switching it shows that vault's top.
  const nav = useHosts((s) => s.navVault);
  const [sel, setSel] = useState<Sel>({ kind: "folder", path: [], vault: nav ?? undefined });
  const [seenNav, setSeenNav] = useState(nav);
  if (seenNav !== nav) {
    setSeenNav(nav);
    setSel({ kind: "folder", path: [], vault: nav ?? undefined });
  }
  const [view, setView] = useState<"list" | "grid">("list");
  const [filter, setFilter] = useState("");
  const [extraFolders, setExtraFolders] = useState<ExtraFolder[]>([]);
  const create = useCreateVault();
  const teams = useMemo(() => teamIds(vaults), [vaults]);
  const [picked, setPicked] = useState<{ sel: readonly string[]; current: string | null }>({ sel: [], current: null });
  const [dlg, setDlg] = useState<Dlg | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // Copy to… / Move to… or a Paste in another vault (owner R3), and its outcome line, kept until dismissed.
  const [copyMove, setCopyMove] = useState<CopyMove | null>(null);
  const [moved, setMoved] = useState<CopyMoveDone | null>(null);
  const moves = useMoves((s) => s.moves);
  // The folder opened from a folder row of the list: its listing takes focus (the row that had it is gone).
  const [focusIn, setFocusIn] = useState<string | null>(null);
  const dragging = useHosts((s) => s.dragging);

  // The palette's New host and Import open here; a new host goes in the folder open in this tab.
  const pathNow = useRef<string[]>(ROOT);
  useEffect(
    () =>
      onOpenEditor((kind, id) => {
        // An existing host loads its own folder, so its target is ROOT, as from the list (no needless discard ask).
        if (kind === "host")
          requestEditor({
            kind: "host",
            id: id ?? null,
            folder: id ? ROOT : pathNow.current,
            vaultId: id ? undefined : createVaultId(),
          });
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

  // A remote desktop server just added (single sign-on finishing in its window): its folder.
  useEffect(() => onShowServerInHosts((server) => setSel({ kind: "remote", server, path: [] })), []);

  // Activity's "Show hosts in Hosts": that vault's folder (the personal vault has no `vault` in the nav).
  useEffect(
    () =>
      onShowInHosts((v, path) => {
        // That vault comes into view at that folder (marked seen here, so the switch keeps the path).
        const team = teamIds(useHosts.getState().vaults).has(v) ? v : undefined;
        showVault(v);
        setSeenNav(team ?? null);
        setSel({ kind: "folder", path: [...path], vault: team });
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
  // A removed vault's section is gone: back to the personal vault's top (adjusted during render, as below).
  if (sel.kind === "folder" && sel.vault && !teams.has(sel.vault)) setSel({ kind: "folder", path: [] });
  // A removed remote desktop server: back to the vault's top too.
  const remoteGone = useRemote((r) => sel.kind === "remote" && r.loaded && !r.servers.some((x) => x.id === sel.server));
  if (remoteGone) setSel({ kind: "folder", path: [] });
  const viewForm = sel.kind === "view" ? views.find((v) => v.id === sel.id) : undefined;
  const listed = useMemo(() => {
    const ctx = { connected, vault: vaultName };
    let base = hosts;
    const shown = (h: HostSummary) => inVault(h, nav, teams);
    if (sel.kind === "recent") base = recent.flatMap((id) => hosts.find((h) => h.id === id && shown(h)) ?? []);
    else if (sel.kind === "connected") base = hosts.filter((h) => connected.has(h.id) && shown(h));
    else if (sel.kind === "view")
      base = viewForm ? hosts.filter((h) => shown(h) && matchesView(h, parseViewQuery(viewForm.query), ctx)) : [];
    // A remote desktop server lists its own connections (RemoteFolder), no hosts.
    else if (sel.kind === "remote") base = [];
    // A folder lists only the hosts directly in it, after its subfolders, as a file manager does (owner ruling);
    // All hosts (the vault's top) lists every host of the vault, and a filter searches the folder's whole subtree.
    else {
      const deep = sel.path.length === 0 || !!filter.trim();
      base = hosts.filter(
        (h) =>
          inVault(h, sel.vault, teams) &&
          (deep || h.folder.length === sel.path.length) &&
          sel.path.every((s, i) => h.folder[i] === s),
      );
    }
    const q = parseViewQuery(filter);
    return base.filter((h) => matchesView(h, q, ctx));
  }, [hosts, teams, nav, recent, connected, sel, viewForm, filter, vaultName]);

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
  // A remote desktop server's folder: the connection its list is on (M3b G8).
  const remotePick = useRemotePick(sel);
  const open = (id: string) => useSessions.getState().open({ hostId: id }, hosts.find((h) => h.id === id)?.label);
  const path = sel.kind === "folder" ? sel.path : ROOT;
  // One vault in view: the open vault decides New folder, Folder settings and the crumbs, never the selection (a
  // Recent, Connected or view selection has no vault of its own; owner R1 review F2).
  const curVault = nav ?? undefined;
  useEffect(() => {
    pathNow.current = path;
  }, [path]);
  // Every folder of vault `id` (the personal one or a team), as "a/b" paths, for the clipboard.
  const foldersOf = (id: string) => {
    const team = teams.has(id) ? id : undefined;
    return [
      ...new Set([
        ...hosts.filter((h) => inVault(h, team, teams)).map((h) => h.folder.join("/")),
        ...extraFolders.filter((f) => f.vault === team).map((f) => f.path.join("/")),
      ]),
    ]
      .filter(Boolean)
      .sort();
  };
  const title =
    sel.kind === "recent"
      ? "Recent"
      : sel.kind === "connected"
        ? "Connected"
        : sel.kind === "view"
          ? (viewForm?.label ?? "View")
          : null;

  // The folder open in the tab moved (or sits inside one that did): follow it to its new path.
  function follow(from: string[], to: string[], inVaultId?: string) {
    // Folders that exist only in the tab (no host or file yet) move with it.
    const mine = (v: string | undefined) => v === inVaultId;
    setExtraFolders((xs) =>
      xs.map((x) =>
        mine(x.vault) && within(x.path, from) ? { ...x, path: [...to, ...x.path.slice(from.length)] } : x,
      ),
    );
    setSel((s) =>
      s.kind === "folder" && mine(s.vault) && from.every((x, i) => s.path[i] === x)
        ? { kind: "folder", path: [...to, ...s.path.slice(from.length)], vault: s.vault }
        : s,
    );
  }

  const clip = useHostClipboard({
    hosts,
    here: nav ?? vault?.id ?? null,
    personal: vault?.id ?? null,
    foldersOf,
    follow,
    onError: setErr,
    onNotice: setNotice,
    onCopyMove: setCopyMove,
  });
  // The palette's Cut / Copy take the checked hosts, else the current row, else the folder open in the tab.
  const marked = picked.sel.length
    ? { hosts: picked.sel, folders: [] }
    : picked.current
      ? { hosts: [picked.current], folders: [] }
      : path.length
        ? { hosts: [], folders: [path] }
        : null;
  useClipActions(clip, marked, path);
  const folderActs: Omit<FolderActions, "onRename"> = {
    onNewFolder: (parent, v) => setDlg({ k: "newfolder", parent, vault: v }),
    onSettings: (folder, v) => requestEditor({ kind: "folder", folder, vaultId: v }),
    onDelete: (folder, v) => setDlg({ k: "delfolder", path: folder, vault: v }),
  };
  // The open folder's subfolders head the list (folders first, as a file manager), while no filter narrows it.
  const subs: SubFolders | undefined =
    sel.kind === "folder" && !filter.trim()
      ? {
          list: subFolders(
            hosts.filter((h) => inVault(h, curVault, teams)),
            extraFolders.filter((x) => x.vault === curVault).map((x) => x.path),
            path,
          ),
          open: (name) => {
            const to: Sel = { kind: "folder", path: [...path, name], vault: curVault };
            setSel(to);
            setFocusIn(selKey(to));
          },
          // The tree's items for that folder, but Rename: its field is in the tree.
          items: (name) =>
            treeItems(
              [...path, name],
              {
                ...folderActs,
                onRename: () => {},
                onDelete: (folder, v) => setDlg({ k: "delfolder", path: folder, vault: v, fromList: true }),
              },
              clip,
              curVault,
            ).filter((i) => i.id !== "rename"),
          isCut: (name) => !!clip.isCut({ folder: [...path, name] }),
          clearCut: clip.clip ? clip.clear : undefined,
          drop: takesDrops(curVault) ? async (name) => setNotice(await dropOn([...path, name], curVault)) : undefined,
          dropOk: dragging.length > 0 && hostsMayLand(dragging, curVault),
        }
      : undefined;

  // The one copy path (P82): Rust re-seals the copy's secrets; they never pass through the webview.
  async function duplicate(id: string) {
    const h = hosts.find((x) => x.id === id);
    if (!h) return;
    setErr(await mutate(() => commands.copyEntries(h.vault_id, [id], [], h.folder)));
  }

  return (
    <div className="hosts-tab">
      <FolderTree
        sel={sel}
        onSelect={(s) => {
          setSel(s);
          setFocusIn(null);
          setErr(null);
        }}
        connectedCount={connected.size}
        extraFolders={extraFolders}
        onOpenVault={(id) => openVault(id)}
        onNewView={() => setDlg({ k: "view", view: null })}
        onOpenKeychain={() => onOpenTool("tool:keychain")}
        onError={setNotice}
        onFolderMoved={follow}
        clip={clip}
        actions={{
          ...folderActs,
          onRename: async (from, name, v) => {
            // A refusal (a non-admin renaming in a team vault, a name core rejects) comes back as the field's error.
            const r = await renameFolderTo(from, name, v);
            if (!r.to) return r.msg;
            follow(from, r.to, v);
            setNotice(r.msg);
            return null;
          },
        }}
      />
      {sel.kind === "remote" ? (
        <RemoteFolder key={selKey(sel)} sel={sel} onSelect={setSel} />
      ) : (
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
                    onClick={() => setSel({ kind: "folder", path: [], vault: curVault })}
                    aria-current={path.length === 0 ? "page" : undefined}
                  >
                    {(curVault && vaults.find((v) => v.id === curVault)?.name) || vault?.name || "Vault"}
                  </button>
                  {path.map((seg, i) => (
                    <span key={i}>
                      {" "}
                      ›{" "}
                      <button
                        className="link-btn"
                        aria-current={i === path.length - 1 ? "page" : undefined}
                        onClick={() => setSel({ kind: "folder", path: path.slice(0, i + 1), vault: curVault })}
                      >
                        {seg}
                      </button>
                    </span>
                  ))}
                </>
              )}
            </nav>
            <div className="toolbar" role="toolbar" aria-label="Hosts actions" data-tour="hosts-actions">
              <Segmented
                mode="pressed"
                aria-label="Layout"
                options={[
                  { value: "list", label: "List", icon: "list" },
                  { value: "grid", label: "Grid", icon: "grid" },
                ]}
                value={view}
                onChange={setView}
              />
              {sel.kind === "folder" && path.length > 0 && (
                <>
                  <IconButton
                    icon="settings"
                    label="Folder settings"
                    onClick={() => requestEditor({ kind: "folder", folder: path, vaultId: curVault })}
                  />
                </>
              )}
              {sel.kind === "view" && viewForm && (
                <IconButton icon="edit" label="Edit view" onClick={() => setDlg({ k: "view", view: viewForm })} />
              )}
              <button className="btn btn-sm" onClick={() => setDlg({ k: "import" })}>
                Import
              </button>
              <IconButton
                icon="folderAdd"
                label="New folder"
                onClick={() => setDlg({ k: "newfolder", parent: path, vault: curVault })}
              />
              <NewMenu folder={path} vaultId={create.id} block={create.block} />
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
            <Callout tone="warn" role="status">
              {notice} <IconButton icon="close" label="Dismiss notice" onClick={() => setNotice(null)} />
            </Callout>
          )}
          {moved && <CopyMoveResult done={moved} onDismiss={() => setMoved(null)} />}
          <HostTable
            hosts={listed}
            // This device is fixed on top of the whole list (the vault root), filtered or not.
            local={sel.kind === "folder" && sel.path.length === 0 && !sel.vault}
            onSelectionChange={(ids, current) => setPicked({ sel: ids, current })}
            view={view}
            connected={connected}
            connecting={connecting}
            onOpen={open}
            onEdit={(id) => requestEditor({ kind: "host", id, folder: ROOT })}
            onDuplicate={duplicate}
            clip={clip}
            folders={subs}
            autoFocus={focusIn === selKey(sel)}
            movingTo={(h) =>
              moves.find((m) => waitingMove(m) && movesHost(m, h, nav ?? vault?.id ?? null))?.to_name ?? null
            }
            onAddTag={(ids) => setDlg({ k: "tag", ids })}
            onExport={(ids) => setDlg({ k: "export", ids })}
            onDelete={(ids) => setDlg({ k: "delete", ids })}
          />
          <p className="hint dim small">
            Double-click or Enter to connect · drag rows onto a folder to move them · right-click or ⋯ for more
          </p>
          <p role="status" className="dim small">
            {clip.copied}
          </p>
        </main>
      )}
      <Rail
        tabId="hosts"
        hostId={sel.kind !== "remote" && railIds.length === 1 ? (railIds[0] ?? null) : null}
        remote={remotePick}
        forRemote={sel.kind === "remote"}
        action={openAction(remotePick)}
      />
      {copyMove && (
        <CopyMoveDialog
          req={copyMove}
          extra={extraFolders}
          onClose={() => setCopyMove(null)}
          onSameVault={(mode, to) =>
            void clip.pasteIn(
              {
                hosts: copyMove.hosts,
                folders: copyMove.folders,
                mode: mode === "move" ? "cut" : "copy",
                vault: copyMove.from,
              },
              to,
            )
          }
          onDone={(d) => {
            setCopyMove(null);
            setMoved(d);
            // A cut that landed is done; a copy stays on the clipboard to paste again.
            if (d.mode === "move") clip.clear();
            void refresh();
            void useMoves.getState().load();
          }}
        />
      )}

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
      {dlg?.k === "tag" && (
        <Ask
          title="Add tag"
          label="Tag"
          action="Add tag"
          onClose={() => setDlg(null)}
          onSubmit={async (v) => {
            const tag = v.replace(/^#/, "");
            if (!tag) return "Enter a tag.";
            const label = new Map(dlg.ids.map((id) => [id, hosts.find((h) => h.id === id)?.label ?? id]));
            const r = await settle(dlg.ids, async (id) => {
              const h = await commands.getHost(id);
              if (!h.tags.includes(tag)) await commands.saveHost({ ...h, tags: [...h.tags, tag] });
            });
            const first = r.failed[0];
            if (first) {
              const failed = r.failed.map((x) => label.get(x.id) ?? x.id);
              toast(partly("Tagged", "tag", dlg.ids.length, failed, first.reason), true);
            } else toast(`Tagged ${dlg.ids.length === 1 ? "1 host" : `${dlg.ids.length} hosts`}`);
            setNotice(r.notice);
            return null;
          }}
        />
      )}
      {dlg?.k === "newfolder" && (
        <Ask
          title="New folder"
          folderIn={dlg.parent}
          vaultId={dlg.vault}
          label={`Name, inside ${dlg.parent.join("/") || (dlg.vault && vaults.find((v) => v.id === dlg.vault)?.name) || vault?.name || "the vault"}`}
          action="Create"
          onClose={() => setDlg(null)}
          onSubmit={async (v) => {
            const p = dlg.parent.concat(splitPath(v));
            if (p.length === dlg.parent.length) return "Enter a name.";
            // Client-side until a host or folder settings are saved in it.
            setExtraFolders((x) => [...x, { vault: dlg.vault, path: p }]);
            setSel({ kind: "folder", path: p, vault: dlg.vault });
            return null;
          }}
        />
      )}
      {dlg?.k === "delfolder" && (
        <Confirm
          title={`Delete folder ${dlg.path.join("/")}?`}
          body={deleteFolderBody(
            hosts.filter((h) => inVault(h, dlg.vault, teams)),
            dlg.path,
          )}
          action="Delete folder"
          onClose={() => setDlg(null)}
          // Back to the folder's row while it is still listed (Cancel, Esc), else to the list's tab stop.
          finalFocus={
            dlg.fromList
              ? () =>
                  [...document.querySelectorAll<HTMLElement>(".hosts-main [data-folder]")].find(
                    (r) => r.dataset.folder === dlg.path[dlg.path.length - 1],
                  ) ??
                  document.querySelector<HTMLElement>('.hosts-main [role="row"][tabindex="0"]') ??
                  true
              : undefined
          }
          onConfirm={async () => {
            const gone = dlg.path;
            const name = gone[gone.length - 1] ?? "";
            const e = outcome(
              await attempt(() =>
                commands.deleteFolder(dlg.vault ?? personalVaultId(), gone).catch((x: unknown) => {
                  // A folder that exists only in this tab has nothing stored to delete.
                  if (!(isAppError(x) && x.kind === "NotFound")) throw x;
                }),
              ),
              `Deleted ${name}`,
              `Couldn't delete ${name}`,
            );
            if (e) return e;
            editorFolderDeleted(gone);
            setExtraFolders((xs) => xs.filter((x) => x.vault !== dlg.vault || !within(x.path, gone)));
            setSel((s) =>
              s.kind === "folder" && s.vault === dlg.vault && within(s.path, gone)
                ? { kind: "folder", path: gone.slice(0, -1), vault: dlg.vault }
                : s,
            );
            return null;
          }}
        />
      )}
      {dlg?.k === "delete" && (
        <Confirm
          title={
            dlg.ids.length === 1
              ? `Delete ${hosts.find((h) => h.id === dlg.ids[0])?.label ?? "host"}?`
              : `Delete ${dlg.ids.length} hosts?`
          }
          body={
            dlg.ids.length === 1
              ? "The host is removed from the vault. Hosts that jump through it will fail to connect."
              : "The hosts are removed from the vault. Hosts that jump through them will fail to connect."
          }
          action={dlg.ids.length === 1 ? "Delete host" : `Delete ${dlg.ids.length} hosts`}
          onClose={() => setDlg(null)}
          // One commit for the whole selection.
          onConfirm={async () => {
            // Named before the delete: the refresh after it drops them.
            const named = names(dlg.ids.map((id) => hosts.find((h) => h.id === id)?.label ?? id));
            return outcome(
              await attempt(() => commands.deleteHosts(dlg.ids)),
              `Deleted ${named}`,
              `Couldn't delete ${named}`,
            );
          }}
        />
      )}
    </div>
  );
}
