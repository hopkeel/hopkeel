import { useCallback, useEffect, useRef, useState } from "react";
import { remoteText } from "../../app/remoteText";
import { MASK, type Container, type Details, type Group, type Usage } from "./parse";
import { readDocker } from "./useDocker";
import type { DockerCtx } from "./ui";
import { IconButton } from "../../app/icons";

const dash = (s: string | null | undefined) => s || "—";

/** Stat tiles (maximized) and the container's facts. `info` undefined: inspect still loading. */
export function Overview({
  c,
  g,
  u,
  info,
  max,
}: {
  c: Container;
  g: Group;
  u?: Usage;
  info?: Details | null;
  max: boolean;
}) {
  const ports = dash(c.ports.replace(/->/g, " → "));
  const rows: [string, string][] = max
    ? [
        ["Status", c.status],
        ["Image", c.image],
        ["Container ID", c.id],
        ["Compose", g.compose ? `${g.name} / ${dash(c.service)} · ${remoteText(g.path)}` : "—"],
        ["Ports", ports],
        ["Networks", dash(info?.networks ?? c.networks)],
        ["Mounts", dash(info?.mounts)],
        ["Restart policy", dash(info?.restart)],
        ["Created", dash(info?.created)],
        ["Command", dash(info?.command)],
      ]
    : [
        ["Image", c.image],
        ["Service", dash(c.service)],
        ["Ports", ports],
        ["Networks", dash(info?.networks ?? c.networks)],
        ["Mounts", dash(info?.mounts)],
        ["ID", c.id],
      ];
  const tiles: [string, string][] = [
    ["CPU", dash(u?.cpu)],
    ["Memory", dash(u?.mem)],
    ["Net I/O", dash(u?.net)],
    ["Restarts", info?.restarts == null ? "—" : String(info.restarts)],
  ];
  return (
    <>
      {max && (
        <div className="dk-tiles">
          {tiles.map(([k, v]) => (
            <div className="dk-tile" key={k}>
              <span className="dk-k">{k}</span>
              <span className="dk-tv">{v}</span>
            </div>
          ))}
        </div>
      )}
      <dl className="dk-kv">
        {rows.map(([k, v]) => (
          <div key={k}>
            <dt className="dk-k">{k}</dt>
            <dd className="dk-v">{v}</dd>
          </div>
        ))}
      </dl>
    </>
  );
}

/** A `--tail 500` snapshot with Refresh (ruling 6). */
export function Logs({ d, id }: { d: DockerCtx; id: string }) {
  const [text, setText] = useState<string | undefined>(undefined);
  // Each read bumps this; an answer is kept only while it is still the latest read (R-07).
  const req = useRef(0);
  const { key, prefix } = d;
  const load = useCallback(() => {
    const mine = ++req.current;
    void readDocker(key, prefix, "logs", [id]).then(
      (r) =>
        req.current === mine &&
        setText(r.ok ? remoteText(r.out) || "No output." : `Could not read the logs: ${r.cause}`),
    );
  }, [key, prefix, id]);
  useEffect(() => {
    load();
    const r = req;
    return () => void r.current++;
  }, [load]);
  return (
    <>
      <div className="dk-ltools">
        <span className="dk-k">Last 500 lines</span>
        <IconButton icon="refresh" label="Refresh" onClick={load} />
      </div>
      <pre className="dk-pre">{text ?? "Reading…"}</pre>
    </>
  );
}

/** Names only: values never leave the backend (ruling P55). */
export function Env({ info }: { info: Details }) {
  return (
    <>
      <p className="dk-note">Values are not shown here; read them with docker inspect in a terminal.</p>
      <div className="dk-env">
        {info.env.map((k, i) => (
          // The list is fixed for this container (inspect is read once), so its order is its identity.
          // oxlint-disable-next-line react/no-array-index-key -- names may repeat; the list never changes
          <div className="dk-envrow" key={i}>
            <span className="dk-mono">{k}</span>
            <span className="dk-mono dk-dim">{MASK}</span>
          </div>
        ))}
      </div>
    </>
  );
}
