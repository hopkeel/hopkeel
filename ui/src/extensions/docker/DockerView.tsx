import { useState } from "react";
import type { SideViewCtx } from "../../features/sidepane/views";
import { useExtVersion } from "../prefs";
import { useExtensionPrefs } from "../registry";
import type { ExtSideView } from "../types";
import { useMaxView } from "../../features/sidepane/useSidePane";
import { ContainerDetails, VIEW_ID } from "./ContainerDetails";
import { Groups } from "./Groups";
import { HostStrip } from "./HostStrip";
import { DockerBar, ImagesTable, type DockerTab } from "./Images";
import { groupContainers } from "./parse";
import { DENIED, ID, MISSING, prefixOf, refreshDocker, runDocker, snapshotOf, useDocker } from "./useDocker";
import type { DockerCtx } from "./ui";
import "./docker.css";

type Ctx = SideViewCtx & { maximized: boolean };
/** An SSH tab's session, or the local tab's: its rows run on this computer. */
const keyOf = (ctx: SideViewCtx) =>
  ctx.route && "Session" in ctx.route ? (ctx.route.Session ?? null) : ctx.local ? ctx.backendId : null;

function DockerView(ctx: Ctx) {
  const key = keyOf(ctx);
  // Kept mounted but hidden while another region is maximized (R-19): no polling then.
  const max = useMaxView(ctx);
  const snap = useDocker(key, ctx.tabId, max === null || max === VIEW_ID, !!ctx.local);
  const { options } = useExtensionPrefs(ID);
  const prefix = prefixOf(options.cmd, !!ctx.local);
  const [sel, setSel] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [tab, setTab] = useState<DockerTab>("containers");
  if (!key) return null;
  if (!snap) return <p className="dk-msg dk-dim">Reading…</p>;
  if (snap.kind === "missing") return <p className="dk-msg dk-dim">{MISSING}</p>;
  if (snap.kind === "denied")
    return (
      <p className="dk-msg warn-text" role="status">
        {DENIED}
      </p>
    );
  if (snap.kind === "error")
    return (
      <p className="dk-msg warn-text" role="status">
        {snap.message}
      </p>
    );
  const d: DockerCtx = {
    key,
    prefix,
    hostId: ctx.hostId,
    local: !!ctx.local,
    tabId: ctx.tabId,
    run: (command, args) => runDocker(key, prefix, command, args),
    act: (command, args) => void runDocker(key, prefix, command, args).then(setNote),
    say: setNote,
  };
  const shown = options.stopped === false ? snap.containers.filter((c) => c.running) : snap.containers;
  const groups = groupContainers(shown);
  const g = groups.find((x) => x.containers.some((c) => c.id === sel));
  const c = g?.containers.find((x) => x.id === sel);
  const details = (c2: NonNullable<typeof c>, g2: NonNullable<typeof g>) => (
    <ContainerDetails key={c2.id} c={c2} g={g2} u={snap.usage.get(c2.id)} d={d} max={ctx.maximized} />
  );
  const status = note && (
    <p className="dk-msg warn-text" role="status">
      {note}
    </p>
  );
  const list = (
    <Groups groups={groups} usage={snap.usage} d={d} max={ctx.maximized} sel={sel} onPick={setSel} details={details} />
  );
  const bar = <DockerBar tab={tab} onTab={setTab} images={snap.images} cs={snap.containers} df={snap.df} d={d} />;
  const images =
    tab === "images" &&
    (snap.images ? (
      <ImagesTable images={snap.images} cs={snap.containers} d={d} />
    ) : (
      <p className="dk-msg warn-text" role="status">
        Could not list the images
      </p>
    ));
  if (!ctx.maximized)
    return (
      <div className="dk">
        {bar}
        {status}
        {images || list}
        {!images && !groups.length && <p className="dk-msg dk-dim">No containers</p>}
      </div>
    );
  return (
    <div className="dk dk-max">
      <HostStrip cs={snap.containers} df={snap.df} d={d} onRefresh={() => refreshDocker(key, prefix)} />
      {bar}
      {status}
      {images ? (
        <div className="dk-ipane">{images}</div>
      ) : (
        <div className="dk-split">
          <nav aria-label="Compose projects and containers" className="dk-nav">
            {list}
            <p className="dk-note dk-navnote">
              Compose projects are detected from the containers&apos; compose labels (project, working directory, config
              files), so nothing has to be configured.
            </p>
          </nav>
          {c && g ? details(c, g) : <p className="dk-msg dk-dim dk-detail">Select a container to see its details.</p>}
        </div>
      )}
    </div>
  );
}

/** "2 compose projects · 7 containers", following the polls. */
function Subtitle({ ctx }: { ctx: SideViewCtx }) {
  useExtVersion((v) => v.version);
  const s = snapshotOf(keyOf(ctx));
  if (s?.kind !== "ok") return null;
  const n = new Set(s.containers.map((c) => c.project).filter(Boolean)).size;
  return `${n} compose project${n === 1 ? "" : "s"} · ${s.containers.length} container${s.containers.length === 1 ? "" : "s"}`;
}

export const dockerView: ExtSideView = {
  id: "containers",
  title: "Docker",
  order: 20,
  available: (ctx) => ctx.route !== null || !!ctx.local,
  subtitle: (ctx) => <Subtitle ctx={ctx} />,
  render: (ctx) => <DockerView {...ctx} />,
};
