import { useCallback, useEffect, useRef, useState } from "react";
import { MASK, type Container, type Details, type Group, type Usage } from "./parse";
import { readDocker } from "./useDocker";
import { ICON, type DockerCtx } from "./ui";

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
        ["Compose", g.compose ? `${g.name} / ${dash(c.service)} · ${g.path}` : "—"],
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
  const [text, setText] = useState<string | null | undefined>(undefined);
  // Each read bumps this; an answer is kept only while it is still the latest read (R-07).
  const req = useRef(0);
  const { key, prefix } = d;
  const load = useCallback(() => {
    const mine = ++req.current;
    void readDocker(key, prefix, "logs", [id]).then((t) => req.current === mine && setText(t));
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
        <button className="sp-btn" onClick={load}>
          Refresh
        </button>
      </div>
      <pre className="dk-pre">
        {text === undefined ? "Reading…" : (text ?? "Could not read the logs.") || "No output."}
      </pre>
    </>
  );
}

/** Values masked; Reveal shows one at a time, held only here (ruling 6). */
export function Env({ info }: { info: Details }) {
  const [shown, setShown] = useState<number | null>(null);
  return (
    <>
      <p className="dk-note">Values are hidden until you reveal them, one at a time.</p>
      <div className="dk-env">
        {info.env.map(([k, v], i) => (
          // The list is fixed for this container (inspect is read once), so its order is its identity.
          // oxlint-disable-next-line react/no-array-index-key -- names may repeat; the list never changes
          <div className="dk-envrow" key={i}>
            <span className="dk-mono">{k}</span>
            <span className={shown === i ? "dk-mono" : "dk-mono dk-dim"}>{shown === i ? v : MASK}</span>
            <button
              className="dk-ib"
              aria-label={`${shown === i ? "Hide" : "Reveal"} ${k}`}
              aria-pressed={shown === i}
              title={shown === i ? "Hide value" : "Reveal value"}
              onClick={() => setShown(shown === i ? null : i)}
            >
              {ICON.eye}
            </button>
          </div>
        ))}
      </div>
    </>
  );
}
