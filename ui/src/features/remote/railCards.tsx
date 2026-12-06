// The details card of a Guacamole connection in Hosts (board GuacHosts, M3b G8): Active now, Credentials and
// Clipboard, as rail cards that show only for the connection the list is on. Recording has no card: the server
// doesn't tell a user whether a connection records.
import type { ReactNode } from "react";
import { registerRailCard } from "../rail/cards";
import { clipboardWords } from "./words";

const HELD = "Held by the server";

const Row = ({ k, children }: Readonly<{ k: string; children: ReactNode }>) => (
  <div className="kv">
    <dt>{k}</dt>
    <dd>{children}</dd>
  </div>
);

const sessions = (n: number | null) =>
  n == null ? "unknown" : n === 0 ? "none" : n === 1 ? "1 session" : `${n} sessions`;

registerRailCard({
  id: "remote.active",
  title: "Active now",
  order: 12,
  forRemote: true,
  // The server counts anyone's sessions on it; who and since when it tells only its administrators.
  summary: ({ remote }) => (remote ? sessions(remote.c.active) : null),
  render: () => null,
});

registerRailCard({
  id: "remote.credentials",
  title: "Credentials",
  order: 14,
  forRemote: true,
  summaryWhenCollapsed: true,
  // A shared view has no login of its own.
  summary: ({ remote }) => (remote && !remote.view ? HELD : null),
  render: ({ remote }) =>
    remote &&
    !remote.view && (
      <>
        <dl className="kvs">
          <Row k="Login">{HELD}</Row>
        </dl>
        <p className="dim small">
          Hopkeel sends no login: the server signs in for you, and never shows Hopkeel the password.
        </p>
      </>
    ),
});

registerRailCard({
  id: "remote.clipboard",
  title: "Clipboard",
  order: 16,
  forRemote: true,
  summaryWhenCollapsed: true,
  summary: ({ remote }) => (remote ? clipboardWords(remote.server) : null),
  render: ({ remote }) =>
    remote && (
      <dl className="kvs">
        <Row k="Copy">{clipboardWords(remote.server)}</Row>
      </dl>
    ),
});
