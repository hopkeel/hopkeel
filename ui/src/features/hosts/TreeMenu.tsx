import { useRef, useState } from "react";
import type { MenuItem } from "../../app/ItemMenu";
import { clipItems, type HostClipboard } from "./clipboard";
import { useFolderNameCheck } from "./useFolderNameCheck";

/** What the folder tree's menu can do; the Hosts tab owns the dialogs and the editor. */
export type FolderActions = {
  /** `vault`: the team vault the folder is in (absent: personal). */
  onNewFolder: (parent: string[], vault?: string) => void;
  /** Starts renaming the folder in place. */
  onRename: (path: string[], vault?: string) => void;
  onSettings: (path: string[], vault?: string) => void;
  onDelete: (path: string[], vault?: string) => void;
  /** Why the folder can't be deleted (the admin-only rule: it holds a key or password), null when it can. */
  deleteBlock?: (path: string[], vault?: string) => string | null;
  /** Why the folder can't be renamed or moved (it would re-seal what it holds), null when it can. */
  moveBlock?: (path: string[], vault?: string) => string | null;
};

/**
 * The folder tree's item list at `path` (`[]`: All hosts or the blank area, the top level): New folder… inside it,
 * Rename, Cut, Copy, Copy to…, Move to…, Folder settings… and Delete… on a folder, and Paste wherever a paste could
 * work (P81).
 */
export function treeItems(path: string[], act: FolderActions, clip?: HostClipboard, vault?: string): MenuItem[] {
  const folder = path.length > 0;
  const sel = { hosts: [], folders: [path] };
  return [
    { id: "new", label: "New folder…", onClick: () => act.onNewFolder(path, vault) },
    ...(folder
      ? [
          {
            id: "rename",
            label: "Rename",
            kbd: "F2",
            keys: "F2",
            disabled: act.moveBlock?.(path, vault) ?? undefined,
            onClick: () => act.onRename(path, vault),
          },
        ]
      : []),
    ...(clip
      ? clipItems({
          onCut: folder ? () => clip.cut(sel) : undefined,
          onCopy: folder ? () => clip.copy(sel) : undefined,
          onPaste: clip.canPaste({ folder: path }) ? () => void clip.paste(path) : undefined,
          onSend: folder ? (mode) => clip.send(mode, sel) : undefined,
        })
      : []),
    ...(folder
      ? [
          { id: "settings", label: "Folder settings…", onClick: () => act.onSettings(path, vault) },
          {
            id: "delete",
            label: "Delete…",
            kbd: "Del",
            keys: "Delete",
            danger: true,
            sep: true,
            disabled: act.deleteBlock?.(path, vault) ?? undefined,
            onClick: () => act.onDelete(path, vault),
          },
        ]
      : []),
  ];
}

/** Renames a tree folder in place: Enter or a blur saves, Esc cancels; an error keeps the field open.
 * `onDone(byKey)` says whether it ended by Enter or Esc (focus goes back) or by a blur (focus stays). */
export function FolderNameInput({
  name,
  onSave,
  onDone,
}: {
  name: string;
  /** Resolves null on success, else the error to show. */
  onSave: (next: string) => Promise<string | null>;
  onDone: (byKey: boolean) => void;
}) {
  const [err, setErr] = useState<string | null>(null);
  const [text, setText] = useState(name);
  const t = text.trim();
  const why = useFolderNameCheck(t && t !== name && !/[/\\]/.test(t) ? [t] : []);
  const shown = err ?? why;
  // Enter then blur (or a blur as the field goes away) must not save twice.
  const busy = useRef(false);
  const byKey = useRef(false);
  const finish = () => {
    busy.current = true;
    onDone(byKey.current);
  };
  async function save(raw: string) {
    if (busy.current) return;
    const next = raw.trim();
    if (!next || next === name) return finish();
    if (/[/\\]/.test(next)) return setErr("A folder name can't contain / or \\.");
    busy.current = true;
    const e = await onSave(next);
    busy.current = false;
    if (e) setErr(e);
    else finish();
  }
  return (
    <span className="rn-edit ti-rename">
      <input
        className="rn-in"
        aria-label="Folder name"
        defaultValue={name}
        // oxlint-disable-next-line jsx-a11y/no-autofocus -- the user just chose Rename (menu or F2)
        autoFocus
        aria-invalid={shown ? true : undefined}
        aria-describedby={shown ? "ti-rename-err" : undefined}
        onChange={(e) => {
          setText(e.currentTarget.value);
          setErr(null);
        }}
        onFocus={(e) => e.currentTarget.select()}
        onClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Enter") {
            e.preventDefault();
            byKey.current = true;
            void save(e.currentTarget.value);
          } else if (e.key === "Escape") {
            e.preventDefault();
            byKey.current = true;
            finish();
          }
        }}
        onBlur={(e) => {
          byKey.current = false;
          void save(e.currentTarget.value);
        }}
      />
      {shown && (
        <span id="ti-rename-err" role="alert" className="err rn-err">
          {shown}
        </span>
      )}
    </span>
  );
}
