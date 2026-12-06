import { useEffect, useState } from "react";
import { Confirm, Modal } from "../../features/hosts/common";
import { useExtensionPrefs } from "../registry";
import { fmtSize, previewItems, type Df, type Item, type PruneKind } from "./parse";
import { ID, readDocker } from "./useDocker";
import { ICON, type DockerCtx } from "./ui";
import { ItemMenu, useItemMenu } from "../../app/ItemMenu";
import { remoteText } from "../../app/remoteText";
import { place } from "../session";
import { MENU_ICON } from "../../app/menuIcons";

/** Each prune row value, its menu label, what its items are called, and its size from `system df`. */
const KINDS: readonly {
  kind: PruneKind;
  /** The prune rows to run, in order. */
  values: readonly string[];
  label: string;
  noun: string;
  size: (d: Df) => number;
}[] = [
  {
    kind: "image",
    values: ["image prune -a -f"],
    label: "Remove unused images…",
    noun: "images",
    size: (d) => d.images.reclaim,
  },
  {
    kind: "container",
    values: ["container prune -f"],
    label: "Remove stopped containers…",
    noun: "containers",
    size: (d) => d.containers.reclaim,
  },
  {
    kind: "builder",
    values: ["builder prune -a -f"],
    label: "Clear build cache…",
    noun: "cache entries",
    size: (d) => d.cache.reclaim,
  },
  {
    kind: "volume",
    values: ["volume prune -a -f"],
    label: "Remove unused volumes…",
    noun: "volumes",
    size: (d) => d.volumes.reclaim,
  },
  {
    kind: "system",
    // Ruling P40: never `system prune`; the three scoped prunes its preview lists, in this order. No networks or volumes.
    values: ["container prune -f", "image prune -a -f", "builder prune -a -f"],
    label: "System clean up…",
    noun: "items",
    size: (d) => d.images.reclaim + d.containers.reclaim + d.cache.reclaim,
  },
];
type Kind = (typeof KINDS)[number];
const SHOWN = 100;

/** Each prune step as done, and as doing. */
const STEP: Record<string, [string, string]> = {
  "container prune -f": ["Removed stopped containers", "removing stopped containers"],
  "image prune -a -f": ["Removed unused images", "removing unused images"],
  "builder prune -a -f": ["Cleared build cache", "clearing build cache"],
};

/** Runs `k`'s prunes in order, stopping at the first failure; null when all succeeded. A failure after a step ran
 * says which ran ("Removed stopped containers; removing unused images failed: …"). */
async function prune(d: DockerCtx, k: Kind): Promise<string | null> {
  const done: string[] = [];
  for (const v of k.values) {
    const e = await d.run("prune", [v]);
    if (e) return done.length ? `${done.join("; ")}; ${STEP[v]?.[1] ?? v} failed: ${e}` : e;
    done.push(STEP[v]?.[0] ?? v);
  }
  return null;
}

/** The preview (ruling: always preview before pruning, default on): what will go, with sizes, then Remove. */
function Preview({ k, d, onClose }: { k: Kind; d: DockerCtx; onClose: () => void }) {
  // undefined: reading; a string: why the preview could not be read.
  const [items, setItems] = useState<Item[] | string | undefined>(undefined);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const { key, prefix } = d;
  useEffect(() => {
    let live = true;
    void readDocker(key, prefix, "df_verbose").then(
      (r) => live && setItems(r.ok ? previewItems(r.out, k.kind) : r.cause),
    );
    return () => {
      live = false;
    };
  }, [key, prefix, k.kind]);
  const title = k.label.replace("…", "");
  return (
    <Modal title={`${title}?`} onClose={onClose}>
      {items === undefined && <p>Reading what would be removed…</p>}
      {typeof items === "string" && <p className="err">Could not list what would be removed: {items}</p>}
      {Array.isArray(items) && !items.length && <p>Nothing to remove.</p>}
      {Array.isArray(items) && !!items.length && (
        <>
          <p>These {k.noun} are currently unused and will be removed (anything else unused by then goes too):</p>
          <ul className="dk-preview">
            {items.slice(0, SHOWN).map((it, i) => (
              // oxlint-disable-next-line react/no-array-index-key -- names may repeat (untagged images); the list is fixed
              <li key={i}>
                <span className="dk-mono">{remoteText(it.name)}</span>
                <span className="dk-dim">{remoteText(it.size)}</span>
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
          disabled={busy || !Array.isArray(items) || !items.length}
          onClick={async () => {
            setBusy(true);
            const e = await prune(d, k);
            setBusy(false);
            if (e) setErr(e);
            else onClose();
          }}
        >
          Remove {Array.isArray(items) ? items.length : ""} {k.noun}
        </button>
      </div>
    </Modal>
  );
}

/** The host strip's Clean up menu: each item with its size; each asks (with a preview unless turned off) before running. */
export function Cleanup({ df, d }: { df: Df; d: DockerCtx }) {
  const preview = useExtensionPrefs(ID).options.preview !== false;
  const [open, setOpen] = useState<Kind | null>(null);
  const menu = useItemMenu();
  return (
    <>
      <ItemMenu
        m={menu}
        label="Clean up"
        trigger={<>Clean up{ICON.down}</>}
        variant="card"
        triggerClass="sp-btn dk-cleanup"
        popupClass="dk-menu"
        itemClass="dk-mi"
        items={KINDS.map((k) => ({
          id: k.kind,
          label: k.label,
          // Each prunes: removed for good.
          icon: MENU_ICON.delete,
          extra: <span className="dk-msize">{fmtSize(k.size(df))}</span>,
          danger: k.kind === "system",
          sep: k.kind === "system",
          onClick: () => setOpen(k),
        }))}
      >
        <span className="dk-mfoot">
          {preview
            ? "Each action shows what is currently unused and asks before running."
            : "Each action asks before running."}
        </span>
      </ItemMenu>
      {open && preview && <Preview k={open} d={d} onClose={() => setOpen(null)} />}
      {open && !preview && (
        <Confirm
          title={`${open.label.replace("…", "")}?`}
          body={`Removes ${open.noun} Docker reports as unused on ${place(d.local)} (about ${fmtSize(open.size(df))}).`}
          action="Remove"
          onConfirm={() => prune(d, open)}
          onClose={() => setOpen(null)}
        />
      )}
    </>
  );
}
