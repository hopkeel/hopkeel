import type { ReactNode } from "react";
import { hopStatus, hopText } from "../../app/tabInfo";
import { AUTH } from "../hosts/common";
import { registerRailCard } from "./cards";
import type { RailCardCtx } from "./cards";

const STATE = { connecting: "Connecting", up: "Connected", closed: "Closed" } as const;

/** One key/value line of a card body: a 72px dim key, then the value. */
const Row = ({ k, mono, children }: { k: ReactNode; mono?: boolean; children: ReactNode }) => (
  <div className="kv">
    <dt>{k}</dt>
    <dd className={mono ? "mono" : undefined}>{children}</dd>
  </div>
);

/** Hops on the way, the target included: a saved host's chain, or what the session has reported. */
const hopCount = ({ host: h, session }: RailCardCtx) =>
  Math.max(h ? h.chain_labels.length + 1 : 0, session?.progress.length ?? 0);

registerRailCard({
  id: "core.host",
  title: "Host",
  order: 10,
  summary: ({ host: h }) => h?.hostname ?? null,
  render: ({ host: h }) =>
    h && (
      <dl className="kvs">
        <Row k="Address" mono>
          {h.hostname}:{h.port}
        </Row>
        {h.folder.length > 0 && <Row k="Folder">{h.folder.join(" / ")}</Row>}
        {h.tags.length > 0 && <Row k="Tags">{h.tags.map((t) => `#${t}`).join(" ")}</Row>}
      </dl>
    ),
});

registerRailCard({
  id: "core.login",
  title: "Login",
  order: 20,
  summary: ({ host: h }) => h?.username ?? null,
  render: ({ host: h }) =>
    h && (
      <dl className="kvs">
        <Row k="User" mono={!!h.username}>
          {h.username ?? <span className="dim">not set</span>}
        </Row>
        <Row k="Identity">
          {h.identity ? `${h.identity} · ${h.auth ? AUTH[h.auth] : ""}` : <span className="dim">username only</span>}
        </Row>
      </dl>
    ),
});

registerRailCard({
  id: "core.route",
  title: "Route",
  order: 30,
  summary: (ctx) => (ctx.host || ctx.session ? (hopCount(ctx) > 1 ? `${hopCount(ctx)} hops` : "Direct") : null),
  render: (ctx) => {
    const { host: h, session } = ctx;
    if (!h && !session) return null;
    // A direct connection has no hop list (owner, 2026-11-18).
    if (hopCount(ctx) <= 1) return <p>Direct</p>;
    if (session?.progress.length)
      return (
        <dl className="kvs">
          {session.progress.map((p) => (
            <Row key={p.hop_index} k={p.hop_index + 1}>
              <span className="hop" data-state={hopStatus(p)}>
                <i className="node" data-state={hopStatus(p)} aria-hidden="true" />
                <span>{p.label}</span>{" "}
                <span className={p.state.type === "Failed" ? "bad" : undefined}>{hopText(p)}</span>
              </span>
            </Row>
          ))}
        </dl>
      );
    return h && <p className="route-path">{[...h.chain_labels, h.label].join(" → ")}</p>;
  },
});

registerRailCard({
  id: "core.session",
  title: "Session",
  order: 40,
  summary: ({ session: s }) => (s ? STATE[s.state] : null),
  render: ({ session: s }) =>
    s && (
      <dl className="kvs">
        <Row k="State">{STATE[s.state]}</Row>
        {s.state === "closed" && (s.error?.message ?? s.reason) && <Row k="Reason">{s.error?.message ?? s.reason}</Row>}
      </dl>
    ),
});

registerRailCard({
  id: "core.tunnels",
  title: "Tunnels",
  order: 50,
  defaultCollapsed: true,
  render: () => <p className="dim">Tunnels arrive in a later version.</p>,
});
