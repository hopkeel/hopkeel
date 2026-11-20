import type { RemoteEntryDto } from "../../bindings";
import { remoteText } from "../../app/remoteText";
import { ItemMenu, type ItemMenuState, type MenuItem } from "../../app/ItemMenu";

export type RowAction = "download" | "rename" | "chmod" | "edit" | "copy" | "delete";

/** Edit opens the file in the OS default app; only a file (or a link to one) can be edited. */
const editable = (e: RemoteEntryDto) => e.kind.type === "File" || (e.kind.type === "Symlink" && !e.kind.data.to_dir);

/**
 * A file row's actions, for its ⋯ menu and its context menu alike. What can't work on this entry is left out (A-09):
 * Edit on a folder, Download on a socket or device. `count` is how many rows Delete covers (the selection).
 */
export function fileItems(entry: RemoteEntryDto, count: number, onAction: (a: RowAction) => void): MenuItem[] {
  const item = (a: RowAction, label: string, more: Partial<MenuItem> = {}): MenuItem => ({
    id: a,
    label,
    onClick: () => onAction(a),
    ...more,
  });
  return [
    ...(entry.kind.type === "Other" ? [] : [item("download", "Download")]),
    ...(editable(entry) ? [item("edit", "Edit")] : []),
    item("rename", "Rename…", { kbd: "F2", keys: "F2" }),
    item("copy", "Copy path"),
    item("chmod", "Permissions…"),
    item("delete", count > 1 ? `Delete ${count} items…` : "Delete…", {
      kbd: "Del",
      keys: "Delete",
      danger: true,
      sep: true,
    }),
  ];
}

/** A row's ⋯ menu; the row's right-click opens the same menu (`m` is the list's). */
export function RowMenu({
  m,
  entry,
  count,
  onAction,
}: {
  m: ItemMenuState;
  entry: RemoteEntryDto;
  count: number;
  onAction: (a: RowAction) => void;
}) {
  return (
    <ItemMenu
      m={m}
      id={entry.path}
      items={fileItems(entry, count, onAction)}
      label={`Actions for ${remoteText(entry.name)}`}
      variant="card"
      triggerClass="sp-ib fv-more"
      stopClick
    />
  );
}
