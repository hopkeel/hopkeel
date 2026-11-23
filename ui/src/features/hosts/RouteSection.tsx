import { useId, useState, type DragEvent, type KeyboardEvent, type ReactNode } from "react";
import { IconButton } from "../../app/icons";
import { ItemMenu, useItemMenu } from "../../app/ItemMenu";
import { carriesSecrets, useHosts, useSameVault } from "../../state/hosts";
import { type Inherited, hostName } from "./common";
import "../rail/rail.css";

const HOP_MIME = "application/x-hopkeel-hop";
const move = (v: readonly string[], from: number, to: number) => {
  const out = [...v];
  const [x] = out.splice(from, 1);
  if (x !== undefined) out.splice(Math.max(0, Math.min(out.length, to)), 0, x);
  return out;
};

/**
 * The editors' Route section (Task E, e3; board M2RouteStepper): numbered hops, then the destination, joined by a
 * line. A route is set here or inherited as a whole: an inherited one is one dimmed block with Override.
 */
export function RouteSection({
  value,
  inherited,
  exclude,
  vaultId,
  dest,
  onChange,
  children,
  secretWhy = null,
}: Readonly<{
  /** This level's own hops; null inherits. */
  value: string[] | null;
  inherited: Inherited<string[]>;
  exclude?: string | null;
  /** The vault of the host or folder being edited: only its hosts can be jump hosts. */
  vaultId?: string | null;
  dest: { label: string; address: string };
  onChange: (v: string[] | null) => void;
  /** More route settings under the steps (the proxy row). */
  children?: ReactNode;
  /** The admin-only rule: a jump host whose credentials are sealed can't be added (their readers would change). */
  secretWhy?: string | null;
}>) {
  const headId = useId();
  const sameVault = useSameVault(vaultId);
  const hosts = useHosts((s) => s.hosts);
  const menu = useItemMenu();
  // Read out after a move (live region): "bastion-eu moved to step 2 of 3".
  const [said, setSaid] = useState("");
  const own = value !== null || !inherited;
  const hops = value ?? inherited?.value ?? [];
  const sub = (id: string) => {
    const x = hosts.find((h) => h.id === id);
    return x ? `${x.username ? `${x.username}@` : ""}${x.hostname}:${x.port}` : "";
  };
  const set = (v: string[]) => onChange(v);
  const reorder = (from: number, to: number) => {
    const next = move(hops, from, to);
    const id = hops[from];
    set(next);
    if (id !== undefined) setSaid(`${hostName(id)} moved to step ${next.indexOf(id) + 1} of ${next.length + 1}`);
  };
  const onKey = (i: number) => (e: KeyboardEvent) => {
    if (!e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
    e.preventDefault();
    reorder(i, e.key === "ArrowUp" ? i - 1 : i + 1);
  };
  const onDrop = (i: number) => (e: DragEvent) => {
    const from = Number(e.dataTransfer.getData(HOP_MIME));
    if (e.dataTransfer.getData(HOP_MIME) === "" || Number.isNaN(from)) return;
    e.preventDefault();
    reorder(from, i);
  };
  const addable = hosts.filter((h) => sameVault(h) && h.id !== exclude && !hops.includes(h.id));

  return (
    <section className="route sec-card" aria-labelledby={headId}>
      <div className="sec-head">
        <h3 id={headId}>Route</h3>
        {own && hops.length > 0 && (
          <span className="route-n">
            {hops.length} {hops.length === 1 ? "jump host" : "jump hosts"}
          </span>
        )}
        {!own && (
          <button type="button" className="btn btn-sm" onClick={() => set([...hops])}>
            Override
          </button>
        )}
        {own && value !== null && inherited && (
          <button
            type="button"
            className="btn btn-sm"
            aria-label="Reset Route to inherited"
            title="Reset to inherited"
            onClick={() => onChange(null)}
          >
            Reset
          </button>
        )}
      </div>
      <ol
        className="route-steps"
        data-inh={!own}
        aria-label={
          own ? "Route, in connection order" : `Route, in connection order, inherited from ${inherited?.from}`
        }
      >
        {hops.map((id, i) => (
          // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- a drop target only; the grip's Alt+↑/↓ is the keyboard way
          <li
            key={id}
            className="route-step"
            onDragOver={own ? (e) => e.dataTransfer.types.includes(HOP_MIME) && e.preventDefault() : undefined}
            onDrop={own ? onDrop(i) : undefined}
          >
            <span className="route-num" aria-hidden="true">
              {i + 1}
            </span>
            <div className="route-name">
              <div className="route-host">{hostName(id)}</div>
              <div className="route-sub">{own ? sub(id) : `from ${inherited?.from}`}</div>
            </div>
            {own && (
              <>
                <IconButton
                  icon="grip"
                  label={`Reorder ${hostName(id)}`}
                  shortcut="drag, or Alt+↑ / Alt+↓"
                  className="route-grip"
                  draggable
                  onDragStart={(e) => {
                    e.dataTransfer.setData(HOP_MIME, String(i));
                    e.dataTransfer.effectAllowed = "move";
                  }}
                  onKeyDown={onKey(i)}
                />
                <IconButton
                  icon="remove"
                  label={`Remove ${hostName(id)}`}
                  onClick={() => set(hops.filter((_, j) => j !== i))}
                />
              </>
            )}
          </li>
        ))}
        <li className="route-step route-dest">
          <span className="route-num" aria-hidden="true">
            {hops.length + 1}
          </span>
          <div className="route-name">
            <div className="route-host">this host</div>
            <div className="route-sub">
              {dest.label} · {dest.address}
            </div>
          </div>
        </li>
      </ol>
      <p role="status" className="sr">
        {said}
      </p>
      {own && (
        <div className="route-add">
          {addable.length ? (
            <ItemMenu
              m={menu}
              items={addable.map((h) => ({
                id: h.id,
                label: h.label,
                disabled: secretWhy && carriesSecrets(h) ? secretWhy : undefined,
                onClick: () => set([...hops, h.id]),
              }))}
              label="Add jump host"
              trigger="Add jump host"
              triggerClass="btn btn-sm"
              variant="card"
              popupClass="route-menu"
              align="start"
            />
          ) : (
            <button type="button" className="btn btn-sm" disabled aria-describedby={`${headId}-none`}>
              Add jump host
            </button>
          )}
          <span className="route-sub" id={`${headId}-none`}>
            {addable.length ? "Adds a hop before this host" : "Every other saved host is already on the route"}
          </span>
        </div>
      )}
      {children && <div className="sec-body">{children}</div>}
    </section>
  );
}
