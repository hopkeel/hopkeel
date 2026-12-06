import { useCallback, useEffect, useMemo, useState } from "react";
import type { GuacConnection } from "../../bindings";
import { useSessions } from "../../state/sessions";
import type { Sel } from "../hosts/FolderTree";
import type { RailCardCtx } from "../rail/cards";
import { subFolders } from "../hosts/FolderRow";
import { IconButton } from "../../app/icons";
import { cantOpen, ConnectionGrid, type Row } from "./ConnectionGrid";
import { cancelSignIn, loadConnections, pick, signIn, signOut, useRemote, waitWords } from "./store";
import { isPool } from "./words";
import "./hosts.css";
// oxlint-disable-next-line import/no-unassigned-import -- registers the connection's details cards on load
import "./railCards";

type At = Extract<Sel, { kind: "remote" }>;

/** Opens connection `c` of server `serverId` in a new tab, named as the server names it. */
export function openConnection(serverId: string, c: GuacConnection) {
  const s = useRemote.getState().servers.find((x) => x.id === serverId);
  // A pool's id is its group's: opened as a connection it would be another connection, or none.
  if (!s || isPool(c)) return;
  useSessions.getState().open(
    {
      remote: {
        serverId,
        serverName: s.name,
        dataSource: c.data_source,
        connectionId: c.id,
        protocol: c.protocol,
      },
    },
    c.name,
  );
}

/** The details card's connection for Hosts' selection `sel`: the one the list is on, while it is in view. */
export function useRemotePick(sel: Sel): RailCardCtx["remote"] {
  const p = useRemote((r) =>
    sel.kind === "remote" && r.picked?.server === sel.server && sel.path.every((x, i) => r.picked?.c.groups[i] === x)
      ? r.picked
      : null,
  );
  const server = useRemote((r) => (p ? r.servers.find((s) => s.id === p.server) : undefined));
  // The latest list's copy (a Refresh changes the counts), and none once it is gone from the list.
  const c = useRemote((r) => {
    const l = p && r.conns[p.server];
    return p && l?.status === "loaded"
      ? l.list.find((x) => isPool(x) === isPool(p.c) && x.id === p.c.id && x.data_source === p.c.data_source)
      : undefined;
  });
  return p && server && c ? { server, c, view: p.view } : null;
}

/** The rail's Open for the picked connection; disabled, saying why, for a pool or a shared view. */
export function openAction(r: RailCardCtx["remote"]) {
  if (!r) return null;
  const row: Row = r.view ? { kind: "view", name: r.view, of: r.c } : { kind: "conn", c: r.c };
  return { label: "Open", onClick: () => openConnection(r.server.id, r.c), why: cantOpen(row) };
}

/** A connection's row, then a row for each of its shared views. */
const withViews = (c: GuacConnection): Row[] => [
  { kind: "conn", c },
  ...c.shared_views.map((name): Row => ({ kind: "view", name, of: c })),
];

/** Hosts' main area for a remote desktop server or one of its groups (M3b G4, board GuacHosts in G8): its sign-in
 * while signed out, else who is signed in, its groups and connections, a filter by name, and Enter or a double-click
 * to open one. */
export function RemoteFolder({ sel, onSelect }: Readonly<{ sel: At; onSelect: (s: Sel) => void }>) {
  const server = useRemote((s) => s.servers.find((x) => x.id === sel.server));
  const conns = useRemote((s) => s.conns[sel.server]);
  const method = useRemote((s) => s.methods[sel.server]);
  const signInError = useRemote((s) => s.signInError[sel.server] ?? null);
  const [filter, setFilter] = useState("");
  const signedIn = server?.state.kind === "SignedIn";
  const id = sel.server;
  // Signed in with nothing loaded yet (signed in elsewhere, or before this tab opened): load the list.
  useEffect(() => {
    if (signedIn && !conns) void loadConnections(id);
  }, [signedIn, conns, id]);
  const rows = useMemo<Row[]>(() => {
    if (conns?.status !== "loaded") return [];
    const q = filter.trim().toLowerCase();
    const under = (c: GuacConnection) => sel.path.every((x, i) => c.groups[i] === x);
    if (q) return conns.list.filter((c) => under(c) && c.name.toLowerCase().includes(q)).flatMap(withViews);
    const subs = subFolders(
      conns.list.map((c) => ({ folder: c.groups })),
      [],
      sel.path,
    );
    return [
      ...subs.map((g): Row => ({ kind: "group", name: g.name })),
      ...conns.list
        .filter((c) => under(c) && c.groups.length === sel.path.length)
        .sort((a, b) => a.name.localeCompare(b.name))
        .flatMap(withViews),
    ];
  }, [conns, filter, sel.path]);
  const onCurrent = useCallback(
    (r: Row | null) =>
      !r || r.kind === "group" ? pick(id, null) : r.kind === "view" ? pick(id, r.of, r.name) : pick(id, r.c),
    [id],
  );
  if (!server) return null;

  const crumbs = [server.name, ...sel.path];
  const st = server.state.kind;
  const who = server.state.kind === "SignedIn" ? server.state.username : null;
  return (
    <main className="hosts-main canvas fade-in rf" aria-label="Remote desktop connections">
      <header className="hosts-head">
        <nav aria-label="Breadcrumb" className="crumbs">
          {crumbs.map((seg, i) => (
            <span key={`${i}:${seg}`}>
              {i > 0 && " › "}
              <button
                type="button"
                className="link-btn"
                aria-current={i === crumbs.length - 1 ? "page" : undefined}
                onClick={() => onSelect({ kind: "remote", server: id, path: sel.path.slice(0, i) })}
              >
                {seg}
              </button>
            </span>
          ))}
        </nav>
        {who !== null && (
          <span className="rf-who">
            <span className="dim">Signed in as {who}</span>
            <span className="dim" aria-hidden="true">
              ·
            </span>
            <button type="button" className="link-btn rf-out" onClick={() => void signOut(id)}>
              Sign out
            </button>
            <IconButton icon="refresh" label="Refresh connections" onClick={() => void loadConnections(id)} />
          </span>
        )}
      </header>
      {st === "SigningIn" ? (
        <div className="rf-state">
          <p role="status">{waitWords(method)}</p>
          <button type="button" className="btn" onClick={() => void cancelSignIn(id)}>
            Cancel
          </button>
        </div>
      ) : !signedIn ? (
        <div className="rf-state">
          <p className="rf-title">
            {st === "SignInNeeded" ? `Your sign-in to ${server.name} expired.` : "Sign in to see connections"}
          </p>
          {signInError && (
            <p role="alert" className="err">
              {signInError}
            </p>
          )}
          <button type="button" className="btn btn-primary" onClick={() => void signIn(id)}>
            {st === "SignInNeeded" ? `Sign in again to ${server.name}` : "Sign in"}
          </button>
        </div>
      ) : (
        <>
          <input
            type="search"
            className="filter"
            aria-label="Filter connections"
            placeholder="Filter by name"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
          />
          {conns?.status === "error" ? (
            <div className="rf-state">
              <p role="alert" className="err">
                {conns.message}
              </p>
              <button type="button" className="btn" onClick={() => void loadConnections(id)}>
                Try again
              </button>
            </div>
          ) : conns?.status === "loaded" ? (
            <ConnectionGrid
              rows={rows}
              empty={filter.trim() ? "No connections match." : "No connections here."}
              onGroup={(name) => onSelect({ kind: "remote", server: id, path: [...sel.path, name] })}
              onOpen={(c) => openConnection(id, c)}
              onCurrent={onCurrent}
            />
          ) : (
            <p role="status" className="dim">
              Loading connections…
            </p>
          )}
          {/* Board GuacHosts' wording, except that pools and shared views don't open in Hopkeel yet. */}
          <p className="hint dim small">
            Folders mirror the server's connection groups, nested as deep as the server has them. Icons show the type: a
            monitor for a remote desktop (RDP or VNC), a prompt for a terminal (SSH), stacked screens for a pool, where
            the server picks a free machine. A shared view sits under its connection; Hopkeel can't open pools or shared
            views yet. You see only what your Guacamole account may read; connections, credentials and permissions are
            managed on the server.
          </p>
        </>
      )}
    </main>
  );
}
