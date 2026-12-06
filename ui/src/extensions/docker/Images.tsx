import { useState } from "react";
import { copyText } from "../../app/clipboard";
import { ItemMenu, useItemMenu, type ItemMenuState, type MenuItem } from "../../app/ItemMenu";
import { Confirm, Modal } from "../../features/hosts/common";
import { place } from "../session";
import { otherTags, unusedOf, usedBy, usersOf, type Image } from "./imageList";
import { fmtSize, type Container, type Df } from "./parse";
import type { DockerCtx } from "./ui";
import { MENU_ICON } from "../../app/menuIcons";

/** How menus and dialogs name a row: its shown name, with the id for a dangling image ("<none> · 7d1e0f3a9b2c"). */
const label = (i: Image) => (i.repo ? i.name : `${i.name} · ${i.id}`);
const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
/** A row's key and menu id: one image id may carry several tags, one row each, and with `--digests` one name may
 * show twice (two digests of one repository). */
const rowId = (i: Image) => `${i.id} ${i.name} ${i.digest ?? ""}`;

/** An image's actions (Copy ID, Remove…): its ⋯ and its row's right-click render this one list (A-09). Removing a
 * tag that other tags share only untags (P117), so only the last tag of an image in use is greyed. */
function imageItems(i: Image, all: readonly Image[], cs: readonly Container[], d: DockerCtx, onRemove: () => void) {
  const n = otherTags(i, all).length && i.ref ? 0 : usedBy(i, all, cs);
  const items: MenuItem[] = [
    {
      id: "copy",
      label: "Copy ID",
      icon: MENU_ICON.copy,
      onClick: () => void copyText(i.id).catch(() => d.say("Copy failed")),
    },
    {
      id: "rm",
      label: "Remove…",
      icon: MENU_ICON.delete,
      danger: true,
      sep: true,
      disabled: n ? `Used by ${plural(n, "container")} — remove them first` : undefined,
      onClick: onRemove,
    },
  ];
  return items;
}

function Row({
  i,
  all,
  cs,
  d,
  m,
  onRemove,
}: {
  i: Image;
  all: readonly Image[];
  cs: readonly Container[];
  d: DockerCtx;
  m: ItemMenuState;
  onRemove: () => void;
}) {
  const id = rowId(i);
  const users = usersOf(i, all, cs);
  const n = usedBy(i, all, cs);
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
        ) : i.repo ? (
          <>
            {i.name} <span className="dk-dim">&lt;none&gt;</span>
          </>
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
          items={imageItems(i, all, cs, d, onRemove)}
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
          <Row key={rowId(i)} i={i} all={images} cs={cs} d={d} m={m} onRemove={() => setRm(i)} />
        ))}
      </div>
      {rm && <RemoveImage i={rm} all={images} cs={cs} d={d} onClose={() => setRm(null)} />}
    </>
  );
}

/** Remove…'s confirm (P117): a tag other tags share goes alone, by its ref; the last tag goes by its ref and takes the
 * image; an untagged image goes by id. Never `-f`. */
function RemoveImage({
  i,
  all,
  cs,
  d,
  onClose,
}: {
  i: Image;
  all: readonly Image[];
  cs: readonly Container[];
  d: DockerCtx;
  onClose: () => void;
}) {
  const others = i.ref ? otherTags(i, all).length : 0;
  const n = usedBy(i, all, cs);
  const run = () => d.run("image_rm", [i.ref ?? i.id]);
  if (others)
    return (
      <Confirm
        title={`Remove tag ${i.name}?`}
        body={`The image stays while ${others} other ${others === 1 ? "tag uses" : "tags use"} it.`}
        action="Remove tag"
        onConfirm={run}
        onClose={onClose}
      />
    );
  return (
    <Confirm
      title={`Remove image ${label(i)} (${i.size})?`}
      body={`ID ${i.id}. ${n ? `Used by ${plural(n, "container")}.` : "No container uses it."}`}
      action="Remove image"
      onConfirm={run}
      onClose={onClose}
    />
  );
}

/** Remove unused images…: each image `image prune -a -f` removes now, once, and the space that frees: system df's
 * reclaimable figure, else "up to" their sizes summed (shared layers make the sum an upper bound). */
export function PruneImages({
  images,
  cs,
  df,
  d,
  onClose,
}: {
  images: readonly Image[];
  cs: readonly Container[];
  df: Df | null;
  d: DockerCtx;
  onClose: () => void;
}) {
  const unused = unusedOf(images, cs);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const freed = df ? fmtSize(df.images.reclaim) : `up to ${fmtSize(unused.reduce((s, i) => s + i.bytes, 0))}`;
  return (
    <Modal title="Remove unused images?" onClose={onClose}>
      {unused.length ? (
        <>
          <p>
            Removes {plural(unused.length, "image")} not used by any container · frees {freed}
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
  df,
  d,
}: {
  tab: DockerTab;
  onTab: (t: DockerTab) => void;
  images: readonly Image[] | null;
  cs: readonly Container[];
  df: Df | null;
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
      {prune && images && <PruneImages images={images} cs={cs} df={df} d={d} onClose={() => setPrune(false)} />}
    </div>
  );
}
