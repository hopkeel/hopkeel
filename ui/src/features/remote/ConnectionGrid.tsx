import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type { GuacConnection } from "../../bindings";
import { Icon } from "../../app/icons";
import { TypeIcon } from "./TypeIcon";
import { isPool, protocolLabel, protocolWord } from "./words";

/** A group, a connection, or one of a connection's shared views (listed under it). */
export type Row =
  | { kind: "group"; name: string }
  | { kind: "conn"; c: GuacConnection }
  | { kind: "view"; name: string; of: GuacConnection };
const rowKey = (r: Row) =>
  r.kind === "group"
    ? `g:${r.name}`
    : r.kind === "view"
      ? `v:${r.of.data_source}:${r.of.id}:${r.name}`
      : `${isPool(r.c) ? "p" : "c"}:${r.c.data_source}:${r.c.id}`;

/** Why a row can't open, or null when it can. */
export const cantOpen = (r: Row): string | null =>
  r.kind === "view"
    ? "Hopkeel can't open a shared view yet."
    : r.kind === "conn" && isPool(r.c)
      ? "Hopkeel can't open a pool yet."
      : null;

const HELD = "Held by the server";
/** "3 of 4 busy" (board GuacHosts); just the size when the server sent no usable count. */
const poolWords = (busy: number | null, of: number) =>
  of === 0 ? "Pool" : busy == null ? `Pool of ${of}` : `${Math.min(busy, of)} of ${of} busy`;
function cells(r: Row): [string, string] {
  if (r.kind === "group") return ["Group", ""];
  if (r.kind === "view") return [`View of ${r.of.name}`, "—"];
  if (r.c.pool != null) return [poolWords(r.c.active, r.c.pool), HELD];
  return [protocolWord(r.c.protocol), HELD];
}

/** A server's groups and connections as a grid (board GuacHosts): arrows move, Enter or a double-click opens a group
 * or a session. Name, Type and Login; the server holds every connection's login (M3b-R7). */
export function ConnectionGrid({
  rows,
  empty,
  onGroup,
  onOpen,
  onCurrent,
}: Readonly<{
  rows: readonly Row[];
  empty: string;
  onGroup: (name: string) => void;
  onOpen: (c: GuacConnection) => void;
  /** The row the keyboard or the pointer is on, or null for an empty list: the details card follows it. Keep it
   * stable (useCallback): a new one each render reports the row again. */
  onCurrent?: (r: Row | null) => void;
}>) {
  const [cur, setCur] = useState(0);
  const els = useRef<(HTMLElement | null)[]>([]);
  // The current row stays in range as the list changes (adjusted during render).
  const at = Math.min(cur, Math.max(0, rows.length - 1));
  if (at !== cur) setCur(at);
  const current = rows[at];
  // The highlighted row of a list just shown (the first view, another folder, a filter, a refresh), or none, goes to
  // the details card; the user's own moves are reported where they happen, in onFocus. The pick lives in the remote
  // store, outside React. `rows` is memoised by the caller, so this runs when the list changes, not every render.
  useEffect(() => {
    onCurrent?.(current ?? null);
  }, [current, onCurrent]);
  if (rows.length === 0) return <p className="empty">{empty}</p>;
  const act = (r: Row) => {
    if (r.kind === "group") onGroup(r.name);
    else if (r.kind === "conn" && !cantOpen(r)) onOpen(r.c);
  };
  const go = (i: number) => {
    const n = Math.max(0, Math.min(rows.length - 1, i));
    setCur(n);
    els.current[n]?.focus();
  };
  const onKey = (e: KeyboardEvent, i: number, r: Row) => {
    const to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: rows.length - 1 }[e.key];
    if (to !== undefined) {
      e.preventDefault();
      go(to);
    } else if (e.key === "Enter") {
      e.preventDefault();
      act(r);
    }
  };
  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-to-interactive-role -- APG data grid: a table with role="grid" and keyboard row navigation
    <table role="grid" aria-label="Connections" className="rf-grid">
      <thead>
        <tr>
          <th>Name</th>
          <th>Type</th>
          <th>Login</th>
        </tr>
      </thead>
      <tbody>
        {rows.map((r, i) => {
          const why = cantOpen(r);
          const [type, login] = cells(r);
          return (
            <tr
              key={rowKey(r)}
              ref={(el) => {
                els.current[i] = el;
              }}
              tabIndex={i === at ? 0 : -1}
              aria-selected={i === at}
              aria-disabled={why ? true : undefined}
              data-kind={r.kind}
              title={why ?? (r.kind === "conn" ? `${r.c.name} · ${protocolLabel(r.c.protocol)}` : undefined)}
              onFocus={() => {
                setCur(i);
                onCurrent?.(r);
              }}
              onDoubleClick={() => act(r)}
              onKeyDown={(e) => onKey(e, i, r)}
            >
              <td>
                <span className="rf-name">
                  {r.kind === "group" ? (
                    <Icon name="folder" className="ti-folder" />
                  ) : r.kind === "view" ? (
                    <span className="dim" aria-hidden="true">
                      ↳
                    </span>
                  ) : (
                    <TypeIcon c={r.c} />
                  )}
                  <span className="rf-text">
                    <span className="rf-label">{r.kind === "conn" ? r.c.name : r.name}</span>
                    {r.kind === "view" && <span className="dim"> · shared view</span>}
                  </span>
                </span>
              </td>
              <td className="dim">{type}</td>
              <td className="dim">{login}</td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}
