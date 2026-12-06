import { useRef, useState, type DragEvent } from "react";
import { Icon, IconButton } from "../../app/icons";
import { OS_DROP_ATTR, OS_FILE_DROP } from "../../app/platform";
import type { RemoteEntryDto } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import type { SideViewCtx } from "../sidepane/views";
import { Breadcrumbs } from "./Breadcrumbs";
import { FileList, shown } from "./FileList";
import { FileDialogs, useFileOps, type Dialog } from "./FileDialogs";
import { useFilesShowing } from "./Attention";
import { Edits } from "./Edits";
import { Transfers } from "./Transfers";
import { useOsDrop } from "./useOsDrop";
import { parentOf, setFiles, useListing, useSftpSession, useTabFiles } from "./useSftp";
import { useFocused } from "../panes/panes";
import { ItemMenu, isMenuKey, useItemMenu, type MenuItem } from "../../app/ItemMenu";
import "./files.css";
import { MENU_ICON } from "../../app/menuIcons";

export const NO_DROP_HINT = "Drop isn't available on this platform yet — use Upload";
/** "deploy@prod-db" for a saved host; a quick connect's tab title already reads that way. */
function useWho(tabId: string, hostId: string | null) {
  const host = useHosts((s) => (hostId ? s.hosts.find((h) => h.id === hostId) : undefined));
  const pane = useFocused(tabId);
  const title = useSessions((s) => (pane ? (s.sessions[pane]?.title ?? "") : ""));
  return host ? `${host.username ? `${host.username}@` : ""}${host.label}` : title;
}
const hasFiles = (e: DragEvent) => !!e.dataTransfer?.types && [...e.dataTransfer.types].includes("Files");

/** SFTP help names config lines and packages in `backticks`: shown as code, not as literal backticks. */
const withCode = (t: string) => t.split("`").map((part, i) => (i % 2 ? <code key={i}>{part}</code> : part));

/** The SFTP browser for the tab's route (`core.files`): one session while mounted, the folder listed on demand. */
export function FilesView(ctx: SideViewCtx & { maximized: boolean }) {
  const { tabId, hostId, route } = ctx;
  const session = useSftpSession(tabId, hostId, route);
  // P23: a conflict asks only on the active tab, with its Files region on screen.
  const active = useUi((s) => s.active === tabId);
  const showing = useFilesShowing(ctx);
  const who = useWho(tabId, hostId);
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
  const ops = useFileOps(tabId, id, path, who);
  useOsDrop(zone, ops.upload);
  // The blank area's context menu: the toolbar's actions (A-09). No Paste: Files has no clipboard of its own yet.
  const blank = useItemMenu();
  const blankItems: MenuItem[] = [
    ...(id && path
      ? [
          { id: "upload", label: "Upload…", icon: MENU_ICON.upload, onClick: ops.pickUpload },
          { id: "mkdir", label: "New folder…", icon: MENU_ICON.newFolder, onClick: () => setDialog({ kind: "mkdir" }) },
        ]
      : []),
    {
      id: "hidden",
      label: hidden ? "Hide hidden files" : "Show hidden files",
      icon: hidden ? MENU_ICON.hide : MENU_ICON.show,
      onClick: () => setFiles(tabId, { hidden: !hidden }),
    },
  ];
  const go = (p: string) => setFiles(tabId, { path: p, filter: "" });
  const open = (e: RemoteEntryDto) => {
    // A socket or device: nothing to open or download (as in the ⋯ menu).
    if (e.kind.type === "Other") return;
    if (e.kind.type === "Dir" || (e.kind.type === "Symlink" && e.kind.data.to_dir)) go(e.path);
    else ops.download([e]);
  };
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
          <Icon name="upload" />
          Upload
        </button>
        <IconButton
          icon="folderAdd"
          label="New folder"
          disabled={!id || !path}
          onClick={() => setDialog({ kind: "mkdir" })}
        />
        <input
          type="search"
          className="fv-filter"
          aria-label="Filter"
          placeholder="Filter"
          value={filter}
          onChange={(e) => setFiles(tabId, { filter: e.target.value })}
        />
        <span className="sp-grow" />
        <IconButton
          icon={hidden ? "eye" : "eyeOff"}
          label="Show hidden files"
          aria-pressed={hidden}
          onClick={() => setFiles(tabId, { hidden: !hidden })}
        />
      </div>
      {path && <Breadcrumbs path={path} onGo={go} />}
      {hint && <p className="fv-note">{NO_DROP_HINT}</p>}
      {warning && seen !== warning && (
        <p role="status" className="fv-note fv-warn">
          {warning} <IconButton icon="close" label="Dismiss note" onClick={() => setSeen(warning)} />
        </p>
      )}
      {(session.error ?? listing?.error) && (
        <p role="alert" className={session.help ? "fv-note fv-help" : "fv-note err"}>
          {session.help && session.error ? withCode(session.error) : (session.error ?? listing?.error)}
        </p>
      )}
      {/* oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- the blank area's menu is a pointer shortcut; the grid takes Shift+F10 when it holds focus, and every item is on the toolbar */}
      <div
        className="fv-body"
        onContextMenu={(e) => {
          // A row opened its own menu already (or the event came through an open menu's backdrop).
          if (e.defaultPrevented) return;
          blank.onContextMenu()(e);
        }}
        onKeyDown={(e) => {
          // Shift+F10 on the grid itself (an empty folder); a row's own keys were handled by the list.
          if (
            !e.defaultPrevented &&
            e.target instanceof HTMLElement &&
            e.target.getAttribute("role") === "grid" &&
            isMenuKey(e)
          )
            blank.onKey("", e);
        }}
      >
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
      <ItemMenu m={blank} items={blankItems} menuLabel="Folder actions" variant="card" />
      <Edits tabId={tabId} />
      <Transfers tabId={tabId} ask={active && showing} />
      <FileDialogs dialog={dialog} ops={ops} onClose={() => setDialog(null)} />
    </div>
  );
}
