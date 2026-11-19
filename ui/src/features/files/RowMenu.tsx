import { Menu } from "@base-ui/react/menu";
import type { RemoteEntryDto } from "../../bindings";

export type RowAction = "download" | "rename" | "chmod" | "copy" | "delete";
const ITEMS: [RowAction | "edit", string][] = [
  ["download", "Download"],
  ["rename", "Rename"],
  ["chmod", "Permissions…"],
  ["edit", "Edit"],
  ["copy", "Copy path"],
];

/** A row's ⋯ menu. Edit (open in an editor) arrives with Task 11. */
export function RowMenu({ entry, onAction }: { entry: RemoteEntryDto; onAction: (a: RowAction) => void }) {
  return (
    <Menu.Root>
      <Menu.Trigger
        className="sp-ib fv-more"
        aria-label={`Actions for ${entry.name}`}
        onClick={(e) => e.stopPropagation()}
      >
        <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
          <circle cx="3" cy="7" r="1.3" fill="currentColor" />
          <circle cx="7" cy="7" r="1.3" fill="currentColor" />
          <circle cx="11" cy="7" r="1.3" fill="currentColor" />
        </svg>
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="rcard-menu-pos" align="end" sideOffset={3} collisionPadding={0}>
          <Menu.Popup className="rcard-menu">
            {ITEMS.map(([a, label]) => (
              <Menu.Item
                key={a}
                className="rcard-mi"
                disabled={a === "edit" || (a === "download" && entry.kind.type === "Other")}
                onClick={() => a !== "edit" && onAction(a)}
              >
                {label}
              </Menu.Item>
            ))}
            <Menu.Separator className="rcard-menu-sep" />
            <Menu.Item className="rcard-mi fv-danger" onClick={() => onAction("delete")}>
              Delete
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
