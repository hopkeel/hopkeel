import { useEffect, useMemo, useState } from "react";
import type { GuacConnection } from "../../bindings";
import { useSessions } from "../../state/sessions";
import type { Sel } from "../hosts/FolderTree";
import { subFolders } from "../hosts/FolderRow";
import { Beta } from "./Beta";
import { ConnectionGrid, type Row } from "./ConnectionGrid";
import { cancelSignIn, loadConnections, signIn, useRemote } from "./store";
import "./hosts.css";

type At = Extract<Sel, { kind: "remote" }>;

/** Opens connection `c` of server `serverId` in a new tab, named as the server names it. */
export function openConnection(serverId: string, c: GuacConnection) {
  const s = useRemote.getState().servers.find((x) => x.id === serverId);
  if (!s) return;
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

/** Hosts' main area for a remote desktop server or one of its groups (M3b G4): its sign-in while signed out, else
 * its groups and connections, a filter by name, and Enter or a double-click to open one. */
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
    if (q)
      return conns.list.filter((c) => under(c) && c.name.toLowerCase().includes(q)).map((c) => ({ kind: "conn", c }));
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
        .map((c): Row => ({ kind: "conn", c })),
    ];
  }, [conns, filter, sel.path]);
  if (!server) return null;

  const crumbs = [server.name, ...sel.path];
  const st = server.state.kind;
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
          ))}{" "}
          <Beta />
        </nav>
      </header>
      {st === "SigningIn" ? (
        <div className="rf-state">
          <p role="status">
            {method?.kind === "SingleSignOn" ? "Finish signing in in the window that opened" : "Signing in…"}
          </p>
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
            />
          ) : (
            <p role="status" className="dim">
              Loading connections…
            </p>
          )}
        </>
      )}
    </main>
  );
}
