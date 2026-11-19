import { useEffect, useState } from "react";
import { Confirm, Modal } from "../../features/hosts/common";
import { useExtensionPrefs } from "../registry";
import { fmtSize, previewItems, type Df, type Item, type PruneKind } from "./parse";
import { ID, readDocker } from "./useDocker";
import { ICON, MoreMenu, type DockerCtx } from "./ui";

/** Each prune row value, its menu label, what its items are called, and its size from `system df`. */
const KINDS: readonly { kind: PruneKind; value: string; label: string; noun: string; size: (d: Df) => number }[] = [
  {
    kind: "image",
    value: "image prune -a -f",
    label: "Remove unused images",
    noun: "images",
    size: (d) => d.images.reclaim,
  },
  {
    kind: "container",
    value: "container prune -f",
    label: "Remove stopped containers",
    noun: "containers",
    size: (d) => d.containers.reclaim,
  },
  {
    kind: "builder",
    value: "builder prune -a -f",
    label: "Clear build cache",
    noun: "cache entries",
    size: (d) => d.cache.reclaim,
  },
  {
    kind: "volume",
    value: "volume prune -a -f",
    label: "Remove unused volumes…",
    noun: "volumes",
    size: (d) => d.volumes.reclaim,
  },
  {
    kind: "system",
    value: "system prune -a -f",
    label: "System prune…",
    noun: "items",
    size: (d) => d.images.reclaim + d.containers.reclaim + d.cache.reclaim,
  },
];
type Kind = (typeof KINDS)[number];
const SHOWN = 100;

/** The preview (ruling: always preview before pruning, default on): what will go, with sizes, then Remove. */
function Preview({ k, d, onClose }: { k: Kind; d: DockerCtx; onClose: () => void }) {
  const [items, setItems] = useState<Item[] | null | undefined>(undefined);
  const [err, setErr] = useState<string | null>(null);
  const { key, prefix } = d;
  useEffect(() => {
    let live = true;
    void readDocker(key, prefix, "df_verbose").then(
      (o) => live && setItems(o === null ? null : previewItems(o, k.kind)),
    );
    return () => {
      live = false;
    };
  }, [key, prefix, k.kind]);
  const title = k.label.replace("…", "");
  return (
    <Modal title={`${title}?`} onClose={onClose}>
      {items === undefined && <p>Reading what would be removed…</p>}
      {items === null && <p className="err">Could not list what would be removed.</p>}
      {items?.length === 0 && <p>Nothing to remove.</p>}
      {!!items?.length && (
        <>
          <p>These {k.noun} will be removed:</p>
          <ul className="dk-preview">
            {items.slice(0, SHOWN).map((it, i) => (
              // oxlint-disable-next-line react/no-array-index-key -- names may repeat (untagged images); the list is fixed
              <li key={i}>
                <span className="dk-mono">{it.name}</span>
                <span className="dk-dim">{it.size}</span>
              </li>
            ))}
          </ul>
          {items.length > SHOWN && <p className="dk-dim">and {items.length - SHOWN} more</p>}
        </>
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
          disabled={!items?.length}
          onClick={async () => {
            const e = await d.run("prune", [k.value]);
            if (e) setErr(e);
            else onClose();
          }}
        >
          Remove {items?.length ?? ""} {k.noun}
        </button>
      </div>
    </Modal>
  );
}

/** The host strip's Clean up menu: each item with its size; each asks (with a preview unless turned off) before running. */
export function Cleanup({ df, d }: { df: Df; d: DockerCtx }) {
  const preview = useExtensionPrefs(ID).options.preview !== false;
  const [open, setOpen] = useState<Kind | null>(null);
  return (
    <>
      <MoreMenu
        label="Clean up"
        title="Clean up"
        className="sp-btn dk-cleanup"
        trigger={<>Clean up{ICON.down}</>}
        items={KINDS.map((k) => ({
          id: k.kind,
          label: (
            <>
              {k.label}
              <span className="dk-msize">{fmtSize(k.size(df))}</span>
            </>
          ),
          danger: k.kind === "system",
          sep: k.kind === "system",
          onClick: () => setOpen(k),
        }))}
        footer={
          <span className="dk-mfoot">
            {preview
              ? "Each action shows exactly what it will remove and asks before running."
              : "Each action asks before running."}
          </span>
        }
      />
      {open && preview && <Preview k={open} d={d} onClose={() => setOpen(null)} />}
      {open && !preview && (
        <Confirm
          title={`${open.label.replace("…", "")}?`}
          body={`Removes ${open.noun} Docker reports as unused on this host (about ${fmtSize(open.size(df))}).`}
          action="Remove"
          onConfirm={() => d.run("prune", [open.value])}
          onClose={() => setOpen(null)}
        />
      )}
    </>
  );
}
