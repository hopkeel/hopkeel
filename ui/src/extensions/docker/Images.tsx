import { useState } from "react";
import { copyText } from "../../app/clipboard";
import { ItemMenu, useItemMenu, type ItemMenuState, type MenuItem } from "../../app/ItemMenu";
import { Confirm, Modal } from "../../features/hosts/common";
import { place } from "../session";
import { unusedOf, usedBy, usersOf, type Image } from "./images";
import { fmtSize, type Container } from "./parse";
import type { DockerCtx } from "./ui";

/** "<none> · 7d1e0f3a9b2c" for a dangling image, else its ref: how menus and dialogs name it. */
const label = (i: Image) => i.ref ?? `<none> · ${i.id}`;
const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
/** A row's key and menu id: one image id may carry several tags, one row each. */
const rowId = (i: Image) => `${i.id} ${i.name}`;

/** An image's actions (Copy ID, Remove…): its ⋯ and its row's right-click render this one list (A-09). */
function imageItems(i: Image, cs: readonly Container[], d: DockerCtx, onRemove: () => void): MenuItem[] {
  const n = usedBy(i, cs);
  return [
    { id: "copy", label: "Copy ID", onClick: () => void copyText(i.id).catch(() => d.say("Copy failed")) },
    {
      id: "rm",
      label: "Remove…",
      danger: true,
      sep: true,
      disabled: n ? `Used by ${plural(n, "container")} — remove them first` : undefined,
      onClick: onRemove,
    },
  ];
}

function Row({
  i,
  cs,
  d,
  m,
  onRemove,
}: {
  i: Image;
  cs: readonly Container[];
  d: DockerCtx;
  m: ItemMenuState;
  onRemove: () => void;
}) {
  const id = rowId(i);
  const users = usersOf(i, cs);
  const n = usedBy(i, cs);
  return (
    // oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- the row's right-click is a pointer shortcut for its ⋯, which the keys reach
    <div
      role="row"
      className="dk-igrid dk-itr"
      onContextMenu={m.onContextMenu(id)}
      onKeyDown={(e) => void m.onKey(id, e)}
    >
      <span role="cell" className="dk-iname">
        {i.ref ? (
          i.name
        ) : (
          <>
            {i.name} <span className="dk-dim">· {i.id}</span>
          </>
        )}
      </span>
      <span role="cell" className="dk-inum">
        {i.size}
      </span>
      <span role="cell" className="dk-dim">
        {i.created}
      </span>
      <span role="cell">
        {users.length ? users.join(", ") : n ? plural(n, "container") : <span className="dk-dim">Not used</span>}
      </span>
      <span role="cell">
        <ItemMenu
          m={m}
          id={id}
          items={imageItems(i, cs, d, onRemove)}
          label={`More actions for ${label(i)}`}
          variant="card"
          triggerClass="ibtn dk-ib"
          popupClass="dk-menu"
          itemClass="dk-mi"
        />
      </span>
    </div>
  );
}

/** The Images list (P104): Repository:Tag, Size, Created, Used by, and each row's actions. */
export function ImagesTable({ images, cs, d }: { images: readonly Image[]; cs: readonly Container[]; d: DockerCtx }) {
  const m = useItemMenu();
  const [rm, setRm] = useState<Image | null>(null);
  if (!images.length) return <p className="dk-msg dk-dim">No images</p>;
  return (
    <>
      <div role="table" aria-label={`Images on ${place(d.local)}`} className="dk-itable">
        <div role="row" className="dk-igrid dk-ith">
          <span role="columnheader">REPOSITORY:TAG</span>
          <span role="columnheader">SIZE</span>
          <span role="columnheader">CREATED</span>
          <span role="columnheader">USED BY</span>
          <span role="columnheader" aria-label="Actions" />
        </div>
        {images.map((i) => (
          <Row key={rowId(i)} i={i} cs={cs} d={d} m={m} onRemove={() => setRm(i)} />
        ))}
      </div>
      {rm && (
        <Confirm
          title={`Remove image ${label(rm)}?`}
          body={`${rm.size} · ID ${rm.id}. No container uses it.`}
          action="Remove image"
          onConfirm={() => d.run("image_rm", [rm.id])}
          onClose={() => setRm(null)}
        />
      )}
    </>
  );
}

/** Remove unused images…: lists what `image prune -a -f` removes now, and the space that frees (their sizes summed). */
export function PruneImages({
  images,
  cs,
  d,
  onClose,
}: {
  images: readonly Image[];
  cs: readonly Container[];
  d: DockerCtx;
  onClose: () => void;
}) {
  const unused = unusedOf(images, cs);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const freed = unused.reduce((s, i) => s + i.bytes, 0);
  return (
    <Modal title="Remove unused images?" onClose={onClose}>
      {unused.length ? (
        <>
          <p>
            Removes {plural(unused.length, "image")} not used by any container · frees {fmtSize(freed)}
          </p>
          <ul className="dk-preview" aria-label="Images to remove">
            {unused.map((i) => (
              <li key={rowId(i)}>
                <span className="dk-mono">{label(i)}</span>
                <span className="dk-dim">{i.size}</span>
              </li>
            ))}
          </ul>
        </>
      ) : (
        <p>Every image is used by a container.</p>
      )}
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className="dlg-actions">
        <button className="btn" onClick={onClose}>
          Cancel
        </button>
        <button
          className="btn btn-danger"
          disabled={busy || !unused.length}
          onClick={async () => {
            setBusy(true);
            const e = await d.run("prune", ["image prune -a -f"]).finally(() => setBusy(false));
            if (e) setErr(e);
            else onClose();
          }}
        >
          Remove {plural(unused.length, "image")}
        </button>
      </div>
    </Modal>
  );
}

export type DockerTab = "containers" | "images";
/** Containers | Images, and on Images its header action. */
export function DockerBar({
  tab,
  onTab,
  images,
  cs,
  d,
}: {
  tab: DockerTab;
  onTab: (t: DockerTab) => void;
  images: readonly Image[] | null;
  cs: readonly Container[];
  d: DockerCtx;
}) {
  const [prune, setPrune] = useState(false);
  return (
    <div className="dk-listbar">
      <div className="seg" role="group" aria-label="Docker list">
        <button aria-pressed={tab === "containers"} onClick={() => onTab("containers")}>
          Containers
        </button>
        <button aria-pressed={tab === "images"} onClick={() => onTab("images")}>
          Images
        </button>
      </div>
      <span className="dk-grow" />
      {tab === "images" && images && (
        <button className="sp-btn" onClick={() => setPrune(true)}>
          Remove unused images…
        </button>
      )}
      {prune && images && <PruneImages images={images} cs={cs} d={d} onClose={() => setPrune(false)} />}
    </div>
  );
}
