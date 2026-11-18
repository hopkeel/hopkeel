import { HOP_LABEL } from "../../state/sessions";
import { AUTH } from "../hosts/common";
import { registerRailCard } from "./cards";

const STATE = { connecting: "Connecting", up: "Connected", closed: "Closed" } as const;

registerRailCard({
  id: "core.host",
  title: "Host",
  order: 10,
  summary: ({ host: h }) => h?.hostname ?? null,
  render: ({ host: h }) =>
    h && (
      <>
        <p>
          <b>{h.label}</b>
        </p>
        <p>
          {h.hostname}:{h.port}
        </p>
        {h.folder.length > 0 && <p className="dim">{h.folder.join(" / ")}</p>}
        {h.tags.length > 0 && <p className="dim">{h.tags.map((t) => `#${t}`).join(" ")}</p>}
      </>
    ),
});

registerRailCard({
  id: "core.login",
  title: "Login",
  order: 20,
  summary: ({ host: h }) => h?.username ?? null,
  render: ({ host: h }) =>
    h && (
      <>
        <p>{h.username ?? <span className="dim">not set</span>}</p>
        <p className="dim">{h.identity ? `${h.identity} · ${h.auth ? AUTH[h.auth] : ""}` : "username only"}</p>
      </>
    ),
});

registerRailCard({
  id: "core.route",
  title: "Route",
  order: 30,
  // A hop is each machine on the way, the target included.
  summary: ({ host: h }) => h && (h.chain_labels.length ? `${h.chain_labels.length + 1} hops` : "Direct"),
  render: ({ host: h, session }) => {
    if (session?.progress.length)
      return (
        <ul>
          {session.progress.map((p) => (
            <li key={p.hop_index}>
              {p.label}{" "}
              <span className={p.state.type === "Failed" ? "bad" : "dim"}>
                {p.state.type === "Failed" ? p.state.data : HOP_LABEL[p.state.type]}
              </span>
            </li>
          ))}
        </ul>
      );
    return h && <p>{h.chain_labels.length ? [...h.chain_labels, h.label].join(" → ") : "Direct"}</p>;
  },
});

registerRailCard({
  id: "core.session",
  title: "Session",
  order: 40,
  summary: ({ session: s }) => (s ? STATE[s.state] : null),
  render: ({ session: s }) =>
    s && (
      <>
        <p>{STATE[s.state]}</p>
        {s.state === "closed" && (s.error?.message ?? s.reason) && (
          <p className="dim">{s.error?.message ?? s.reason}</p>
        )}
      </>
    ),
});

registerRailCard({
  id: "core.tunnels",
  title: "Tunnels",
  order: 50,
  defaultCollapsed: true,
  render: () => <p className="dim">Tunnels arrive in a later version.</p>,
});
