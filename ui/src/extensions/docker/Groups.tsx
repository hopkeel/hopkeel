import { Fragment, useState, type ReactNode } from "react";
import { copyText } from "../../app/clipboard";
import { Confirm } from "../../features/hosts/common";
import type { Container, Group, Usage } from "./parse";
import { ICON, type DockerCtx } from "./ui";
import { ItemMenu, useItemMenu, type ItemMenuState } from "../../app/ItemMenu";
import { ContainerMenu } from "./ContainerMenu";
import { remoteText } from "../../app/remoteText";
import { Icon } from "../../app/icons";
import { MENU_ICON } from "../../app/menuIcons";

/** A container's dot: up, unhealthy (amber) or not running (ring). */
export const dotOf = (c: Container) => (c.health === "unhealthy" ? "warn" : c.running ? "up" : "off");

const Count = ({ g }: { g: Group }) => (
  <span className={g.unhealthy ? "dk-count warn-text" : "dk-count"}>
    {g.running}/{g.containers.length} running
  </span>
);

/** Up, Restart and ⋯ (Pull, Copy path, Down…) for a compose project; off without exactly one valid compose file. The
 * buttons show only maximized; the project header's right-click opens the ⋯ list (`m`) either way (A-09). */
function ProjectActions({ g, d, m, max }: { g: Group; d: DockerCtx; m: ItemMenuState; max: boolean }) {
  const [ask, setAsk] = useState<"up -d" | "down" | null>(null);
  const { project, file } = g;
  const why = project && file ? undefined : "Needs exactly one compose file (this project has several, or none valid)";
  const run = (a: string) =>
    project && file ? d.run("compose_action", [project, file, a]) : Promise.resolve(why ?? null);
  const act = (a: string) => project && file && d.act("compose_action", [project, file, a]);
  return (
    <>
      {max && (
        <>
          {/* A-08 rule 5 with the table's Run (play); Restart is text (P77, one glyph per verb on the card); a disabled
          one says why. */}
          <button
            className="ibtn dk-ib"
            aria-label={`Compose up ${g.name}`}
            title={why ?? `Compose up ${g.name}`}
            disabled={!!why}
            onClick={() => setAsk("up -d")}
          >
            <Icon name="play" />
          </button>
          <button
            className="sp-btn"
            aria-label={`Restart project ${g.name}`}
            title={why ?? `Restart project ${g.name}`}
            disabled={!!why}
            onClick={() => act("restart")}
          >
            Restart
          </button>
        </>
      )}
      <ItemMenu
        m={m}
        label={max ? `More actions for ${g.name}` : undefined}
        menuLabel={`Actions for project ${g.name}`}
        variant="card"
        triggerClass="ibtn dk-ib"
        popupClass="dk-menu"
        itemClass="dk-mi"
        items={[
          { id: "pull", label: "Pull images", icon: MENU_ICON.download, disabled: why, onClick: () => act("pull") },
          {
            id: "copy",
            label: "Copy compose file path",
            icon: MENU_ICON.copy,
            onClick: () => void copyText(g.path).catch(() => d.say("Copy failed")),
          },
          {
            id: "down",
            label: "Down (stop and remove containers)…",
            icon: MENU_ICON.stop,
            danger: true,
            sep: true,
            disabled: why,
            onClick: () => setAsk("down"),
          },
        ]}
      />
      {ask === "down" && (
        <Confirm
          title={`Down ${g.name}?`}
          body={`Stops and removes the containers and networks of ${g.name} (${remoteText(file ?? "")}). Volumes stay.`}
          action="Down"
          onConfirm={() => run("down")}
          onClose={() => setAsk(null)}
        />
      )}
      {ask === "up -d" && (
        <Confirm
          title={`Compose up ${g.name}?`}
          body={`Creates or recreates the containers of ${g.name} from ${remoteText(file ?? "")}; a changed service restarts.`}
          action="Up"
          onConfirm={() => run("up -d")}
          onClose={() => setAsk(null)}
        />
      )}
    </>
  );
}

function Row({ c, u, d, on, onPick }: { c: Container; u?: Usage; d: DockerCtx; on: boolean; onPick: () => void }) {
  // The row's right-click and Shift+F10 open the details' ⋯ list (A-09).
  const menu = useItemMenu();
  return (
    <>
      <button
        className="dk-crow"
        aria-pressed={on}
        onClick={onPick}
        onContextMenu={menu.onContextMenu()}
        onKeyDown={(e) => void menu.onKey("", e)}
      >
        <span className={`dk-dot ${dotOf(c)}`} />
        <span className="dk-cname">{c.name}</span>
        <span className="dk-status">{c.status}</span>
        <span className="dk-num dk-cpu">{u?.cpu ?? "—"}</span>
        <span className="dk-num dk-mem">{u?.mem ?? "—"}</span>
      </button>
      <ContainerMenu c={c} d={d} m={menu} />
    </>
  );
}

type Props = {
  groups: readonly Group[];
  usage: Map<string, Usage>;
  d: DockerCtx;
  max: boolean;
  sel: string | null;
  onPick: (id: string | null) => void;
  /** The inline details under the selected row (not maximized). */
  details: (c: Container, g: Group) => ReactNode;
};

/** Compose projects (then Standalone), each collapsible, with its containers. */
export function Groups({ groups, ...rest }: Props) {
  return groups.map((g) => <GroupBlock key={g.name} g={g} {...rest} />);
}

function GroupBlock({ g, usage, d, max, sel, onPick, details }: Omit<Props, "groups"> & { g: Group }) {
  const [shut, setShut] = useState(false);
  // A compose project's header: its right-click and Shift+F10 open the project's ⋯ list (A-09).
  const menu = useItemMenu();
  const open = !shut;
  return (
    <div className="dk-group">
      {/* oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- the header's right-click is a pointer shortcut; Shift+F10 on its toggle opens it */}
      <div
        className="dk-ghead"
        onContextMenu={g.compose ? menu.onContextMenu() : undefined}
        onKeyDown={g.compose ? (e) => void menu.onKey("", e) : undefined}
      >
        <button className="dk-grp" aria-expanded={open} onClick={() => setShut(open)}>
          {ICON.chevron}
          {max ? (
            <span className="dk-gtext">
              <span>
                <span className="dk-gname">{g.name}</span> <Count g={g} />
              </span>
              <span className="dk-path">{remoteText(g.path)}</span>
            </span>
          ) : (
            <>
              <span className="dk-gname">{g.name}</span>
              <span className="dk-kind">{g.compose ? "compose" : ""}</span>
              <span className="dk-path dk-path-end">{remoteText(g.path)}</span>
              <Count g={g} />
            </>
          )}
        </button>
        {g.compose && <ProjectActions g={g} d={d} m={menu} max={max} />}
      </div>
      {open &&
        g.containers.map((c) => (
          <Fragment key={c.id}>
            <Row
              c={c}
              u={usage.get(c.id)}
              d={d}
              on={sel === c.id}
              onPick={() => onPick(sel === c.id && !max ? null : c.id)}
            />
            {!max && sel === c.id && details(c, g)}
          </Fragment>
        ))}
    </div>
  );
}
