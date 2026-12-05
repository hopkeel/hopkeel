import { useRef, useState, type KeyboardEvent } from "react";
import type { GuacConnection } from "../../bindings";
import { Icon } from "../../app/icons";
import { OsGlyph } from "../os/OsGlyph";
import { protocolLabel, protocolWord } from "./words";

export type Row = { kind: "group"; name: string } | { kind: "conn"; c: GuacConnection };
const DESKTOP = { shape: "desktop", mark: null } as const;
const rowKey = (r: Row) => (r.kind === "group" ? `g:${r.name}` : `c:${r.c.data_source}:${r.c.id}`);

/** A server's groups and connections as a grid: arrows move, Enter or a double-click opens (a group, or a session). */
export function ConnectionGrid({
  rows,
  empty,
  onGroup,
  onOpen,
}: Readonly<{
  rows: readonly Row[];
  empty: string;
  onGroup: (name: string) => void;
  onOpen: (c: GuacConnection) => void;
}>) {
  const [cur, setCur] = useState(0);
  const els = useRef<(HTMLElement | null)[]>([]);
  // The current row stays in range as the list changes (adjusted during render).
  const at = Math.min(cur, Math.max(0, rows.length - 1));
  if (at !== cur) setCur(at);
  if (rows.length === 0) return <p className="empty">{empty}</p>;
  const act = (r: Row) => (r.kind === "group" ? onGroup(r.name) : onOpen(r.c));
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
    <table role="grid" aria-label="Connections" className="ht-list rf-grid">
      <thead>
        <tr>
          <th>Name</th>
          <th>Protocol</th>
        </tr>
      </thead>
      <tbody>
        {rows.map((r, i) => (
          <tr
            key={rowKey(r)}
            ref={(el) => {
              els.current[i] = el;
            }}
            tabIndex={i === at ? 0 : -1}
            aria-selected={i === at}
            title={r.kind === "conn" ? `${r.c.name} · ${protocolLabel(r.c.protocol)}` : undefined}
            onFocus={() => setCur(i)}
            onDoubleClick={() => act(r)}
            onKeyDown={(e) => onKey(e, i, r)}
          >
            <td>
              <span className="ht-name">
                {r.kind === "group" ? (
                  <Icon name="folder" className="ti-folder" />
                ) : (
                  <span className="rf-mark" aria-hidden="true">
                    <OsGlyph glyph={DESKTOP} />
                  </span>
                )}
                <span className="ht-label">{r.kind === "group" ? r.name : r.c.name}</span>
              </span>
            </td>
            <td className="dim">{r.kind === "group" ? "Group" : protocolWord(r.c.protocol)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
