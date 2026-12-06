import type { ReactNode } from "react";
import { Cleanup } from "./Cleanup";
import { fmtSize, type Container, type Df } from "./parse";
import type { DockerCtx } from "./ui";
import { place } from "../session";
import { ItemMenu, useItemMenu } from "../../app/ItemMenu";
import { sessionEditItems } from "../../app/editTargets";
import { MENU_ICON } from "../../app/menuIcons";

const Stat = ({ k, children }: { k: string; children: ReactNode }) => (
  <div className="dk-stat">
    <span className="dk-k">{k}</span>
    <span>{children}</span>
  </div>
);
const N = ({ n }: { n: number }) => <span className="dk-mono">{n}</span>;

/** Engine, container and image counts, disk use by kind and Clean up (maximized view, SidepaneMax board). */
export function HostStrip({
  cs,
  df,
  d,
  onRefresh,
}: {
  cs: readonly Container[];
  df: Df | null;
  d: DockerCtx;
  onRefresh: () => void;
}) {
  const running = cs.filter((c) => c.running).length;
  const menu = useItemMenu();
  const parts = df
    ? ([
        ["images", df.images.size, "dk-c1"],
        ["volumes", df.volumes.size, "dk-c2"],
        ["build cache", df.cache.size, "dk-c3"],
        ["containers", df.containers.size, "dk-c4"],
      ] as const)
    : [];
  const total = parts.reduce((a, [, n]) => a + n, 0);
  const reclaim = df ? df.images.reclaim + df.containers.reclaim + df.volumes.reclaim + df.cache.reclaim : 0;
  return (
    <section aria-label={`Docker on ${place(d.local)}`} className="dk-strip">
      <Stat k="Engine">
        <span className="dk-mono">{df?.engine ?? "—"}</span>
      </Stat>
      <Stat k="Containers">
        <N n={running} /> running · <N n={cs.length - running} /> stopped
      </Stat>
      {df && (
        <Stat k="Images">
          <N n={df.images.total} /> · <N n={df.images.total - df.images.active} /> unused
        </Stat>
      )}
      {df && (
        <div className="dk-disk">
          <span className="dk-diskhead">
            <span>Disk {fmtSize(total)}</span>
            <span>{fmtSize(reclaim)} reclaimable</span>
          </span>
          <div
            className="dk-bar"
            role="img"
            aria-label={`Disk use: ${parts.map(([n, b]) => `${n} ${fmtSize(b)}`).join(", ")}`}
          >
            {parts.map(([n, b, c]) => (
              <span key={n} className={c} style={{ width: `${total ? (b / total) * 100 : 0}%` }} />
            ))}
          </div>
          <span className="dk-legend">
            {parts.map(([n, b, c]) => (
              <span key={n}>
                <span className={`${c}-t`}>■</span> {n} {fmtSize(b)}
              </span>
            ))}
          </span>
        </div>
      )}
      <span className="dk-grow" />
      {df && <Cleanup df={df} d={d} />}
      <ItemMenu
        m={menu}
        label="More Docker actions"
        variant="card"
        triggerClass="ibtn dk-ib"
        popupClass="dk-menu"
        itemClass="dk-mi"
        items={[
          { id: "refresh", label: "Refresh now", icon: MENU_ICON.refresh, onClick: onRefresh },
          // The host it runs on and its jump hosts, read as the menu opens (owner, 2026-12-05); none on a local tab.
          ...(menu.openFor !== null && !d.local
            ? sessionEditItems(d.hostId)
                .filter((x) => x.id === "edit-host" || x.id.startsWith("edit-hop-"))
                .map((x, i) => (i === 0 ? { ...x, sep: true } : x))
            : []),
        ]}
      />
    </section>
  );
}
