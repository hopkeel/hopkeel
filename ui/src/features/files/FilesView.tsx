import { useRef, useState, type DragEvent } from "react";
import { OS_DROP_ATTR, OS_FILE_DROP } from "../../app/platform";
import type { RemoteEntryDto } from "../../bindings";
import type { SideViewCtx } from "../sidepane/views";
import { Breadcrumbs } from "./Breadcrumbs";
import { FileList, shown } from "./FileList";
import { FileDialogs, useFileOps, type Dialog } from "./FileDialogs";
import { Transfers } from "./Transfers";
import { useOsDrop } from "./useOsDrop";
import { parentOf, setFiles, useListing, useSftpSession, useTabFiles } from "./useSftp";
import "./files.css";

export const NO_DROP_HINT = "Drop isn't available on this platform yet — use Upload";
const hasFiles = (e: DragEvent) => !!e.dataTransfer?.types && [...e.dataTransfer.types].includes("Files");

/** The SFTP browser for the tab's route (`core.files`): one session while mounted, the folder listed on demand. */
export function FilesView({ tabId, route }: SideViewCtx & { maximized: boolean }) {
  const session = useSftpSession(tabId, route);
  const id = session.opened?.id ?? null;
  const path = useTabFiles(tabId, "path");
  const hidden = useTabFiles(tabId, "hidden");
  const filter = useTabFiles(tabId, "filter");
  const rev = useTabFiles(tabId, "rev");
  const listing = useListing(id, path, rev);
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [seen, setSeen] = useState<string | null>(null);
  const [hint, setHint] = useState(false);
  const zone = useRef<HTMLDivElement>(null);
  const listFocus = useRef(false);
  const ops = useFileOps(tabId, id, path);
  useOsDrop(zone, ops.upload);
  const go = (p: string) => setFiles(tabId, { path: p, filter: "" });
  const open = (e: RemoteEntryDto) =>
    e.kind.type === "Dir" || (e.kind.type === "Symlink" && e.kind.data.to_dir) ? go(e.path) : ops.download([e]);
  const warning = session.opened?.warning;
  const onDrag = (e: DragEvent) => {
    if (OS_FILE_DROP || !hasFiles(e)) return;
    setHint(e.type === "dragover");
  };
  return (
    // oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- drag feedback only; Upload is the keyboard path
    <div
      ref={zone}
      className="fv"
      {...{ [OS_DROP_ATTR]: OS_FILE_DROP && id ? "" : undefined }}
      onDragOver={onDrag}
      onDragLeave={onDrag}
      onDrop={onDrag}
    >
      <div className="fv-tools">
        <button className="sp-btn" disabled={!id || !path} onClick={ops.pickUpload}>
          Upload
        </button>
        <button className="sp-btn" disabled={!id || !path} onClick={() => setDialog({ kind: "mkdir" })}>
          New folder
        </button>
        <input
          type="search"
          className="fv-filter"
          aria-label="Filter"
          placeholder="Filter"
          value={filter}
          onChange={(e) => setFiles(tabId, { filter: e.target.value })}
        />
        <span className="sp-grow" />
        <button className="sp-btn" aria-pressed={hidden} onClick={() => setFiles(tabId, { hidden: !hidden })}>
          Show hidden
        </button>
      </div>
      {path && <Breadcrumbs path={path} onGo={go} />}
      {hint && <p className="fv-note">{NO_DROP_HINT}</p>}
      {warning && seen !== warning && (
        <p role="status" className="fv-note fv-warn">
          {warning}{" "}
          <button className="fv-tbtn" onClick={() => setSeen(warning)}>
            Dismiss
          </button>
        </p>
      )}
      {(session.error ?? listing?.error) && (
        <p role="alert" className="fv-note err">
          {session.error ?? listing?.error}
        </p>
      )}
      <div className="fv-body">
        {listing?.entries ? (
          <FileList
            key={path}
            entries={shown(listing.entries, hidden, filter)}
            focusRef={listFocus}
            onOpen={open}
            onUp={() => path && go(parentOf(path))}
            onAction={(a, list) => ops.act(a, list, setDialog)}
          />
        ) : (
          !session.error && !listing?.error && <p className="sp-empty">Loading…</p>
        )}
      </div>
      <Transfers tabId={tabId} />
      <FileDialogs dialog={dialog} ops={ops} onClose={() => setDialog(null)} />
    </div>
  );
}
