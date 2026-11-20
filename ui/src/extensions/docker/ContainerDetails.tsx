import { useEffect, useId, useState } from "react";
import { setMax } from "../../features/sidepane/useSidePane";
import { useSessions } from "../../state/sessions";
import { Env, Logs, Overview } from "./DetailPanes";
import { DetailTabs, type Tab } from "./DetailTabs";
import { dotOf } from "./Groups";
import { parseInspect, shellInput, type Container, type Details, type Group, type Usage } from "./parse";
import { readDocker } from "./useDocker";
import type { DockerCtx } from "./ui";
import { ContainerMenu } from "./ContainerMenu";
import { IconButton } from "../../app/icons";

export const VIEW_ID = "docker.containers";

/** Open shell (ruling P2): a new tab to the same host (or a local tab on this computer) whose first input is
 * `<prefix> exec -it '<id>' sh`. */
const openShell = (d: DockerCtx, c: Container) => {
  const input = shellInput(d.prefix, c.id);
  const target = d.local ? { local: true } : d.hostId ? { hostId: d.hostId } : null;
  if (input && target) useSessions.getState().open(target, c.name, undefined, { initialInput: input });
};

function Actions({ c, d }: { c: Container; d: DockerCtx }) {
  const act = (a: string) => d.act("container_action", [a, c.id]);
  return (
    <>
      {/* A-08 rule 4: Open shell has no table icon, so it is text. Restart is text too (P77): the circular arrow is the
          Logs tab's Refresh on this card, and restarting drops the container's connections. */}
      <button
        className="sp-btn"
        aria-label={`Open shell in ${c.name}`}
        title="Opens in a new tab"
        disabled={!c.running || (!d.hostId && !d.local)}
        onClick={() => openShell(d, c)}
      >
        Open shell
      </button>
      <button className="sp-btn" aria-label={`Restart ${c.name}`} onClick={() => act("restart")}>
        Restart
      </button>
      <ContainerMenu c={c} d={d} label={`More actions for ${c.name}`} />
    </>
  );
}

/** One container: inline under its row, or the right panel when maximized. The parent keys it by container id. */
export function ContainerDetails({
  c,
  g,
  u,
  d,
  max,
}: {
  c: Container;
  g: Group;
  u?: Usage;
  d: DockerCtx;
  max: boolean;
}) {
  const [tab, setTab] = useState<Tab>("overview");
  // undefined: reading; a string: why inspect failed.
  const [info, setInfo] = useState<Details | string | undefined>(undefined);
  const base = useId();
  const { key, prefix } = d;
  useEffect(() => {
    let live = true;
    void readDocker(key, prefix, "inspect", [c.id]).then(
      (r) => live && setInfo(r.ok ? (parseInspect(r.out) ?? "not an inspect result") : r.cause),
    );
    return () => {
      live = false;
    };
  }, [key, prefix, c.id]);
  const tabs = <DetailTabs tab={tab} onTab={setTab} base={base} />;
  const details = typeof info === "object" ? info : null;
  const missing = (
    <p className="dk-note">{info === undefined ? "Reading…" : `Could not inspect this container: ${String(info)}`}</p>
  );
  const body = (
    <div role="tabpanel" id={`${base}-panel`} aria-labelledby={`${base}-tab-${tab}`} className="dk-tbody">
      {tab === "overview" && <Overview c={c} g={g} u={u} info={details} max={max} />}
      {tab === "logs" && <Logs d={d} id={c.id} />}
      {tab === "env" && (details ? <Env info={details} /> : missing)}
      {tab === "inspect" && (details ? <pre className="dk-pre">{details.text}</pre> : missing)}
    </div>
  );
  if (max)
    return (
      <section aria-label="Container details" className="dk-detail">
        <div className="dk-dhead">
          <span className={`dk-dot ${dotOf(c)}`} />
          <h2 className="dk-h2">{c.name}</h2>
          <span className="dk-dim">{g.compose ? `service of ${g.name}` : "standalone container"}</span>
          <span className="dk-grow" />
          <button className="sp-btn" aria-label={`Show logs for ${c.name}`} onClick={() => setTab("logs")}>
            Show logs
          </button>
          <Actions c={c} d={d} />
        </div>
        {tabs}
        {body}
      </section>
    );
  return (
    <div className="dk-card">
      {tabs}
      {body}
      <div className="dk-cardbar">
        <button className="sp-btn" aria-label={`Show logs for ${c.name}`} onClick={() => setTab("logs")}>
          Show logs
        </button>
        <Actions c={c} d={d} />
        <span className="dk-grow" />
        <IconButton
          icon="maximize"
          label={`Open ${c.name} in full view`}
          className="dk-ib dk-ob"
          onClick={() => setMax(d.tabId, VIEW_ID)}
        />
      </div>
    </div>
  );
}
