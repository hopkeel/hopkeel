import type { RemoteEntryDto } from "../../bindings";
import { remoteText } from "../../app/remoteText";
import { ItemMenu, type ItemMenuState, type MenuItem } from "../../app/ItemMenu";
import { MENU_ICON } from "../../app/menuIcons";

export type RowAction = "download" | "rename" | "chmod" | "edit" | "copy" | "delete";
const ROW_ICON = {
  download: MENU_ICON.download,
  rename: MENU_ICON.rename,
  chmod: MENU_ICON.none,
  edit: MENU_ICON.edit,
  copy: MENU_ICON.copy,
  delete: MENU_ICON.delete,
} as const satisfies Record<RowAction, unknown>;

/** Edit opens the file in the OS default app; only a file (or a link to one) can be edited. */
const editable = (e: RemoteEntryDto) => e.kind.type === "File" || (e.kind.type === "Symlink" && !e.kind.data.to_dir);

/** What Download takes from `list`: a socket or device has nothing to download. */
export const downloadable = (list: readonly RemoteEntryDto[]) => list.filter((e) => e.kind.type !== "Other");

/**
 * A file row's actions, for its ⋯ menu and its context menu alike. What can't work is left out (A-09): Edit on a
 * folder, Download on a socket or device. `sel` is what the menu acts on: the row, or the whole selection it is in;
 * on several rows only Download and Delete apply, and say how many.
 */
export function fileItems(
  entry: RemoteEntryDto,
  sel: readonly RemoteEntryDto[],
  onAction: (a: RowAction) => void,
): MenuItem[] {
  const count = sel.length;
  const item = (a: RowAction, label: string, more: Partial<MenuItem> = {}): MenuItem => ({
    id: a,
    label,
    icon: ROW_ICON[a],
    onClick: () => onAction(a),
    ...more,
  });
  if (count > 1) {
    const n = downloadable(sel).length;
    return [
      ...(n ? [item("download", n > 1 ? `Download ${n} items` : "Download")] : []),
      item("delete", `Delete ${count} items…`, { kbd: "Del", keys: "Delete", danger: true, sep: true }),
    ];
  }
  return [
    ...(entry.kind.type === "Other" ? [] : [item("download", "Download")]),
    ...(editable(entry) ? [item("edit", "Edit")] : []),
    item("rename", "Rename…", { kbd: "F2", keys: "F2" }),
    item("copy", "Copy path"),
    item("chmod", "Permissions…"),
    item("delete", "Delete…", {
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
  sel,
  onAction,
}: {
  m: ItemMenuState;
  entry: RemoteEntryDto;
  sel: readonly RemoteEntryDto[];
  onAction: (a: RowAction) => void;
}) {
  return (
    <ItemMenu
      m={m}
      id={entry.path}
      items={fileItems(entry, sel, onAction)}
      label={`Actions for ${remoteText(entry.name)}`}
      variant="card"
      triggerClass="sp-ib fv-more"
      stopClick
    />
  );
}
