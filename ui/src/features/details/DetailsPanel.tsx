import { useHosts } from "../../state/hosts";
import { HOP_LABEL } from "../../state/sessions";
import { toggleDetails, useUi } from "../../state/ui";
import { AUTH } from "../hosts/common";
import { listSections, registerSection, type SectionCtx } from "./sections";
import "./details.css";

const STATE = { connecting: "Connecting", up: "Connected", closed: "Closed" } as const;

registerSection({
  id: "host", title: "Host", order: 10,
  render: ({ host: h }) => h && (
    <>
      <p><b>{h.label}</b></p>
      <p>{h.hostname}:{h.port}</p>
      {h.folder.length > 0 && <p className="dim">{h.folder.join(" / ")}</p>}
      {h.tags.length > 0 && <p className="dim">{h.tags.map((t) => `#${t}`).join(" ")}</p>}
    </>
  ),
});

registerSection({
  id: "login", title: "Login", order: 20,
  render: ({ host: h }) => h && (
    <>
      <p>{h.username ?? <span className="dim">not set</span>}</p>
      <p className="dim">{h.identity ? `${h.identity} · ${h.auth ? AUTH[h.auth] : ""}` : "username only"}</p>
    </>
  ),
});

registerSection({
  id: "route", title: "Route", order: 30,
  render: ({ host: h, session }) => {
    if (session?.progress.length) return (
      <ul>{session.progress.map((p) => (
        <li key={p.hop_index}>{p.label} <span className={p.state.type === "Failed" ? "bad" : "dim"}>{p.state.type === "Failed" ? p.state.data : HOP_LABEL[p.state.type]}</span></li>
      ))}</ul>
    );
    return h && <p>{h.chain_labels.length ? [...h.chain_labels, h.label].join(" → ") : "Direct"}</p>;
  },
});

registerSection({
  id: "session", title: "Session", order: 40,
  render: ({ session: s }) => s && (
    <>
      <p>{STATE[s.state]}</p>
      {s.state === "closed" && (s.error?.message ?? s.reason) && <p className="dim">{s.error?.message ?? s.reason}</p>}
    </>
  ),
});

registerSection({ id: "tunnels", title: "Tunnels", order: 50, render: () => <p className="dim">Tunnels arrive in a later version.</p> });

/** Right-hand sidebar for one host; open or collapsed state is shared by every place it appears. */
export function DetailsPanel({ hostId, session }: { hostId: string | null; session?: SectionCtx["session"] }) {
  const open = useUi((s) => s.detailsOpen);
  const host = useHosts((s) => s.hosts.find((h) => h.id === hostId)) ?? null;
  const ctx = { host, session };
  return (
    <aside aria-label="Details" className="details" data-open={open}>
      <div className="details-head">
        {open && <h2>Details</h2>}
        <button className="details-toggle" aria-label={open ? "Hide details" : "Show details"} aria-expanded={open} aria-controls="details-body" onClick={toggleDetails}>{open ? "›" : "‹"}</button>
      </div>
      {open && <div id="details-body">{host || session ? listSections().map((s) => {
        const body = s.render(ctx);
        return body == null || body === false ? null : <section key={s.id} aria-labelledby={`details-${s.id}`}><h3 id={`details-${s.id}`}>{s.title}</h3>{body}</section>;
      }) : <p className="dim details-hint">Select a host to see its details</p>}</div>}
    </aside>
  );
}
