import { useEffect, useState } from "react";
import { useShallow } from "zustand/shallow";
import { commands, type TunnelDto } from "../../bindings";
import { toast, toastFailed } from "../../app/toast";
import { remoteText } from "../../app/remoteText";
import { Confirm } from "../hosts/common";
import "./tunnels.css";
import { StartStop, startStopItem, stateText } from "./StartStop";
import { ItemMenu, useItemMenu, type MenuItem } from "../../app/ItemMenu";
import { bytes, KIND_LABEL, rowKey, specText, uptime, useTunnels } from "./store";
import { useNowSecs } from "./useNow";
import { TunnelForm, type Owner } from "./TunnelForm";
import { IconButton } from "../../app/icons";
import { MENU_ICON } from "../../app/menuIcons";

const same = (a: readonly string[] | null, b: readonly string[]) => !!a && a.join("/") === b.join("/");

/** The Tunnels section of a host's settings (own and inherited, board 7), or of a folder's (its own, no Start). */
export function HostTunnels(owner: Owner) {
  const host = "hostId" in owner;
  const rows = useTunnels(
    useShallow((s) =>
      "hostId" in owner
        ? s.rows.filter((r) => r.host_id === owner.hostId).sort((a, b) => Number(!!a.folder) - Number(!!b.folder))
        : // A folder's tunnel is listed once per host below it; show it once.
          s.rows.filter((r, i, all) => same(r.folder, owner.folder) && all.findIndex((x) => x.id === r.id) === i),
    ),
  );
  const failed = useTunnels((s) => s.failed);
  const listErr = useTunnels((s) => s.error);
  const now = useNowSecs();
  const [adding, setAdding] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [asking, setAsking] = useState<TunnelDto | null>(null);
  useEffect(() => void useTunnels.getState().refresh(), []);
  // Each row's buttons as its context menu (A-09); Shift+F10 from a button opens it.
  const menu = useItemMenu();
  /** Null when deleted, else why not (the Confirm shows it). */
  const del = async (r: TunnelDto): Promise<string | null> => {
    let why: string | null = null;
    try {
      await commands.deleteTunnel(r.id);
      setErr(null);
      toast(`Deleted ${r.label}`);
    } catch (e) {
      why = toastFailed(`Couldn't delete ${r.label}`, e);
    }
    await useTunnels.getState().refresh();
    return why;
  };
  return (
    <section className="host-tunnels sec-card" aria-label="Tunnels">
      <div className="sec-head">
        <h3>Tunnels</h3>
        <IconButton icon="add" label="Add tunnel" onClick={() => setAdding(true)} disabled={adding} />
      </div>
      {rows.length === 0 && !adding && (
        <p className="sec-empty">
          {host
            ? "No tunnels on this host yet. Tunnels forward ports and run without a terminal."
            : "No tunnels in this folder yet. Every host in it gets the ones you add."}
        </p>
      )}
      {rows.length > 0 && (
        <div role="list" className="tun-list">
          {rows.map((r) => {
            const inherited = host && !!r.folder;
            // While up, `error` is a warning; it shows on the row either way.
            const raw = failed[rowKey(r)] ?? r.error;
            const e = raw ? remoteText(raw) : null;
            const note = inherited
              ? `Inherited from folder ${r.folder?.join("/")}/ · ${r.label}${e ? ` · ${e}` : ""}`
              : (e ??
                (r.state === "up"
                  ? `${r.label} · ${r.up_since ? uptime(r.up_since, now) : "up"} · ${bytes(r.up + r.down)}`
                  : r.label));
            const dot = inherited && r.state === "stopped" ? "inherited" : r.state;
            const items: MenuItem[] = [
              ...(host ? [startStopItem(r)] : []),
              ...(inherited
                ? []
                : [
                    {
                      id: "delete",
                      label: "Delete…",
                      icon: MENU_ICON.delete,
                      danger: true,
                      onClick: () => setAsking(r),
                    },
                  ]),
            ];
            const k = rowKey(r);
            return (
              // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- the right-click is a pointer shortcut for the row's own buttons, which take Shift+F10
              <div
                role="listitem"
                key={k}
                className="tun-item"
                onContextMenu={items.length ? menu.onContextMenu(k) : undefined}
                onKeyDown={items.length ? (ev) => void menu.onKey(k, ev) : undefined}
              >
                {/* A-08 status cell: shape plus its text. */}
                <span className="tun-state" data-state={r.state}>
                  <span className="tun-dot" data-dot={dot} aria-hidden="true" />
                  {stateText(r)}
                  {inherited ? ", inherited" : ""}
                </span>
                <span className="tun-kind">{KIND_LABEL[r.kind]}</span>
                <div className="tun-main">
                  <div className="mono tun-spec-text">{specText(r)}</div>
                  <div className={e ? "tun-note warn-text" : "tun-note dim"}>{note}</div>
                </div>
                <span className="dim tun-when">
                  {r.auto_start ? `Auto with ${host ? (owner.hostLabel ?? "") : "each host"}` : "Manual"}
                </span>
                <span className="tun-act">
                  {host && <StartStop r={r} />}
                  {!inherited && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      aria-label={`Delete tunnel ${r.label}`}
                      onClick={() => setAsking(r)}
                    >
                      Delete…
                    </button>
                  )}
                </span>
                {items.length > 0 && (
                  <ItemMenu m={menu} id={k} items={items} menuLabel={`Actions for tunnel ${r.label}`} />
                )}
              </div>
            );
          })}
        </div>
      )}
      {(err ?? listErr) && (
        <p role="alert" className="err">
          {err ?? `Tunnels could not be loaded: ${listErr}`}
        </p>
      )}
      {adding && <TunnelForm {...owner} onDone={() => setAdding(false)} />}
      {asking && (
        <Confirm
          title={`Delete tunnel ${asking.label}?`}
          body={
            [
              asking.folder ? "Every host in this folder loses it." : null,
              rows.some((x) => x.id === asking.id && (x.state === "up" || x.state === "starting"))
                ? "It is running and stops first."
                : null,
            ]
              .filter(Boolean)
              .join(" ") || undefined
          }
          action="Delete"
          onConfirm={() => del(asking)}
          onClose={() => setAsking(null)}
        />
      )}
    </section>
  );
}
