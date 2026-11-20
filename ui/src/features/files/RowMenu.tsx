import { Menu } from "@base-ui/react/menu";
import type { RemoteEntryDto } from "../../bindings";
import { remoteText } from "../../app/remoteText";
import { Icon } from "../../app/icons";
import { useMenu } from "../../app/menus";

export type RowAction = "download" | "rename" | "chmod" | "edit" | "copy" | "delete";
const ITEMS: [RowAction, string][] = [
  ["download", "Download"],
  ["rename", "Rename"],
  ["chmod", "Permissions…"],
  ["edit", "Edit"],
  ["copy", "Copy path"],
];

/** A row's ⋯ menu. Edit opens the file in the OS default app; only a file (or a link to one) can be edited. */
const editable = (e: RemoteEntryDto) => e.kind.type === "File" || (e.kind.type === "Symlink" && !e.kind.data.to_dir);

export function RowMenu({ entry, onAction }: { entry: RemoteEntryDto; onAction: (a: RowAction) => void }) {
  const menu = useMenu();
  return (
    <Menu.Root {...menu.root}>
      <Menu.Trigger
        className="sp-ib fv-more"
        aria-label={`Actions for ${remoteText(entry.name)}`}
        title={`Actions for ${remoteText(entry.name)}`}
        onClick={(e) => e.stopPropagation()}
      >
        <Icon name="more" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="rcard-menu-pos" align="end" sideOffset={3} collisionPadding={0}>
          <Menu.Popup finalFocus={menu.finalFocus} className="rcard-menu">
            {ITEMS.map(([a, label]) => (
              <Menu.Item
                key={a}
                className="rcard-mi"
                disabled={(a === "edit" && !editable(entry)) || (a === "download" && entry.kind.type === "Other")}
                onClick={() => onAction(a)}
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
