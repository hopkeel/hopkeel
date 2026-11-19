import { useEffect, useId, useState } from "react";
import { copyText } from "../../app/clipboard";
import { Confirm } from "../../features/hosts/common";
import { setMax } from "../../features/sidepane/useSidePane";
import { useSessions } from "../../state/sessions";
import { Env, Logs, Overview } from "./DetailPanes";
import { DetailTabs, type Tab } from "./DetailTabs";
import { dotOf } from "./Groups";
import { parseInspect, shellInput, type Container, type Details, type Group, type Usage } from "./parse";
import { readDocker } from "./useDocker";
import { MoreMenu, type DockerCtx } from "./ui";
import { IconButton } from "../../app/icons";

export const VIEW_ID = "docker.containers";

/** Open shell (ruling P2): a new tab to the same host whose first input is `<prefix> exec -it '<id>' sh`. */
const openShell = (d: DockerCtx, c: Container) => {
  const input = shellInput(d.prefix, c.id);
  if (input && d.hostId) useSessions.getState().open({ hostId: d.hostId }, c.name, undefined, { initialInput: input });
};

function Actions({ c, d }: { c: Container; d: DockerCtx }) {
  const [ask, setAsk] = useState<"stop" | "rm" | null>(null);
  const act = (a: string) => d.act("container_action", [a, c.id]);
  return (
    <>
      {/* A-08 rule 4: Open shell has no table icon, so it is text. Restart is text too (P77): the circular arrow is the
          Logs tab's Refresh on this card, and restarting drops the container's connections. */}
      <button
        className="sp-btn"
        aria-label={`Open shell in ${c.name}`}
        title="Opens in a new tab"
        disabled={!c.running || !d.hostId}
        onClick={() => openShell(d, c)}
      >
        Open shell
      </button>
      <button className="sp-btn" aria-label={`Restart ${c.name}`} onClick={() => act("restart")}>
        Restart
      </button>
      <MoreMenu
        label={`More actions for ${c.name}`}
        items={[
          c.running
            ? { id: "stop", label: "Stop…", onClick: () => setAsk("stop") }
            : { id: "start", label: "Start", onClick: () => act("start") },
          c.state === "paused"
            ? { id: "unpause", label: "Unpause", onClick: () => act("unpause") }
            : { id: "pause", label: "Pause", disabled: !c.running, onClick: () => act("pause") },
          {
            id: "copy",
            label: "Copy container ID",
            onClick: () => void copyText(c.id).catch(() => d.say("Copy failed")),
          },
          { id: "rm", label: "Remove container…", danger: true, sep: true, onClick: () => setAsk("rm") },
        ]}
      />
      {ask && (
        <Confirm
          title={`${ask === "rm" ? "Remove" : "Stop"} ${c.name}?`}
          body={
            ask === "rm"
              ? "Removes the container and its writable layer. Its volumes stay."
              : "The container stops. Start it again from this menu."
          }
          action={ask === "rm" ? "Remove" : "Stop"}
          onConfirm={() => d.run("container_action", [ask, c.id])}
          onClose={() => setAsk(null)}
        />
      )}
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
