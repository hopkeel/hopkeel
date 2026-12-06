import { Fragment, type ReactNode } from "react";
import { HostPen, useHopHost } from "../../app/RouteEdit";
import { chainHops, hopStatus, isDirect, programTitleOf } from "../../app/tabInfo";
import type { ChainProgressDto } from "../../bindings";
import type { Session } from "../../state/sessions";
import { AUTH } from "../hosts/common";
import { useSettings } from "../../state/tabs";
import { useLocalInfo } from "../local/local";
import { LOCAL_ROUTE } from "../local/LocalRow";
import { useHostOs } from "../os/osCache";
import { osGlyph, osName } from "../os/osShape";
import { OsGlyph } from "../os/OsGlyph";
import { TotpCard } from "../totp/TotpCard";
import { tunnelsCard } from "../tunnels/card";
import { registerRailCard } from "./cards";
import type { RailCardCtx } from "./cards";

const STATE = { idle: "Not connected", connecting: "Connecting", up: "Connected", closed: "Closed" } as const;

/** One key/value line of a card body: a 72px dim key, then the value. */
const Row = ({ k, mono, children }: { k: ReactNode; mono?: boolean; children: ReactNode }) => (
  <div className="kv">
    <dt>{k}</dt>
    <dd className={mono ? "mono" : undefined}>{children}</dd>
  </div>
);

/** "today 10:02", "yesterday 18:40", else the date: when the OS was last detected. */
export function detectedWhen(at: number, now = Date.now()) {
  const d = new Date(at);
  const day = (t: number) => new Date(t).toDateString();
  const hm = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  if (day(at) === day(now)) return `today ${hm}`;
  if (day(at) === day(now - 86_400_000)) return `yesterday ${hm}`;
  return d.toLocaleDateString();
}

/** OS, Kernel and Detected rows for a saved host; nothing until its OS has been detected. */
function OsRows({ hostId }: { hostId: string }) {
  const os = useHostOs(hostId);
  if (!os) return null;
  return (
    <>
      <Row k="OS">
        <span className="rail-os">
          <span className="osg">
            <OsGlyph glyph={osGlyph(os)} size={24} />
          </span>
          {osName(os)}
        </span>
      </Row>
      {os.kernel && (
        <Row k="Kernel" mono>
          {[os.kernel, os.arch].filter(Boolean).join(" · ")}
        </Row>
      )}
      <Row k="Detected">
        <span className="dim">on connect, {detectedWhen(os.detectedAt)}</span>
      </Row>
    </>
  );
}

/** The local terminal's Host card: this device's OS, and the shell and folder it starts with. */
function LocalRows() {
  const info = useLocalInfo((s) => s.info);
  const shell = useSettings((s) => s.local.shell);
  const cwd = useSettings((s) => s.local.cwd);
  const os = info?.os;
  return (
    <dl className="kvs">
      <Row k="OS">
        {os ? (
          <span className="rail-os">
            <span className="osg">
              <OsGlyph glyph={osGlyph(os)} size={24} />
            </span>
            {osName(os)}
          </span>
        ) : (
          <span className="dim">not detected</span>
        )}
      </Row>
      {os?.kernel && (
        <Row k="Kernel" mono>
          {[os.kernel, os.arch].filter(Boolean).join(" · ")}
        </Row>
      )}
      <Row k="Shell" mono>
        {shell || info?.shell || <span className="dim">default</span>}
      </Row>
      <Row k="Start folder" mono>
        {cwd || info?.home || <span className="dim">home</span>}
      </Row>
    </dl>
  );
}

/** The Session card's Title row: what is running, when the "Show program titles in tabs" setting is on. */
function TitleRow({ s }: { s: Session }) {
  const show = useSettings((x) => x.programTitles);
  const title = programTitleOf(s, show);
  return title ? <Row k="Title">{title}</Row> : null;
}

/** A hop's name in the Route card, with its pencil while it is a saved host this device may edit (owner, 2026-12-05). */
function HopName({ hostId, p }: { hostId: string | null; p: ChainProgressDto }) {
  const hop = useHopHost(hostId, p.hop_index, p.label);
  return (
    <span className="route-stop">
      {p.label}
      <HostPen hostId={hop} className="rcard-edit" />
    </span>
  );
}

/** The rail's own lowercase wording for a hop, as on the board ("bastion-eu up"). */
const HOP = { Connecting: "connecting", Authenticating: "authenticating", Up: "up" } as const;
const hopNote = (p: ChainProgressDto) => (p.state.type === "Failed" ? p.state.data : HOP[p.state.type]);

/** Hops on the way, the target included; 0 until known (a quick connect before its first progress event). */
const hopCount = ({ host: h, session }: RailCardCtx) => Math.max(chainHops(h), session?.progress.length ?? 0);
const direct = ({ host: h, session }: RailCardCtx) => isDirect(session ?? { progress: [] }, chainHops(h));

registerRailCard({
  id: "core.host",
  title: "Host",
  order: 10,
  summaryWhenCollapsed: true,
  summary: ({ host: h, session }) => (session?.target.local ? LOCAL_ROUTE : (h?.hostname ?? null)),
  render: ({ host: h, session }) =>
    session?.target.local ? (
      <LocalRows />
    ) : (
      h && (
        <dl className="kvs">
          <Row k="Address" mono>
            {h.hostname}:{h.port}
          </Row>
          <OsRows hostId={h.id} />
          {h.folder.length > 0 && <Row k="Folder">{h.folder.join(" / ")}</Row>}
          {h.tags.length > 0 && <Row k="Tags">{h.tags.map((t) => `#${t}`).join(" ")}</Row>}
        </dl>
      )
    ),
});

registerRailCard({
  id: "core.login",
  title: "Login",
  order: 20,
  summaryWhenCollapsed: true,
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
  id: "core.totp",
  title: "One-time code",
  order: 25,
  // Only for a saved host that resolves a code (its own, its identity's or a folder's).
  render: ({ host: h, session }) => (h?.totp && !session?.target.local ? <TotpCard hostId={h.id} /> : null),
});

registerRailCard({
  id: "core.route",
  title: "Route",
  order: 30,
  summary: (ctx) => (hopCount(ctx) === 0 ? null : direct(ctx) ? "Direct" : `${hopCount(ctx)} hops`),
  render: (ctx) => {
    const { host: h, session } = ctx;
    if (hopCount(ctx) === 0) return null;
    // A direct connection has no hop list (owner, 2026-11-18); the header's "Direct" says it all.
    if (direct(ctx)) return null;
    if (session?.progress.length)
      return (
        <dl className="kvs">
          {session.progress.map((p) => (
            <Row key={p.hop_index} k={p.hop_index + 1}>
              <span className="hop" data-state={hopStatus(p)}>
                <i className="node" data-state={hopStatus(p)} aria-hidden="true" />
                <HopName hostId={h?.id ?? null} p={p} />{" "}
                <span className={p.state.type === "Failed" ? "bad" : undefined}>{hopNote(p)}</span>
              </span>
            </Row>
          ))}
        </dl>
      );
    return (
      h && (
        <p className="route-path">
          {[...h.chain_labels, h.label].map((label, i) => (
            <Fragment key={i < h.chain_labels.length ? (h.chain_ids[i] ?? label) : h.id}>
              {i > 0 && " → "}
              <span className="route-stop">
                {label}
                <HostPen hostId={i < h.chain_labels.length ? (h.chain_ids[i] ?? null) : h.id} className="rcard-edit" />
              </span>
            </Fragment>
          ))}
        </p>
      )
    );
  },
});

registerRailCard({
  id: "core.session",
  title: "Session",
  order: 40,
  // Lowercase in the header, as on the board; the body keeps the capital.
  summary: ({ session: s }) => (s ? STATE[s.state].toLowerCase() : null),
  render: ({ session: s }) =>
    s && (
      <dl className="kvs">
        <Row k="State">{STATE[s.state]}</Row>
        <TitleRow s={s} />
        {s.state === "closed" && (s.error?.message ?? s.reason) && <Row k="Reason">{s.error?.message ?? s.reason}</Row>}
      </dl>
    ),
});

registerRailCard(tunnelsCard);
