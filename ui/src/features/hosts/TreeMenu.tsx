import { Menu } from "@base-ui/react/menu";
import { useRef } from "react";
import { menuReplaced } from "../../app/menus";
import { ClipItems, pasteShown, type HostClipboard } from "./clipboard";

/** Where the folder tree's menu opened: a folder (`[]`: All hosts or the blank area, the top level), at an element
 * (the keyboard) or the pointer. */
export type TreeMenuAt = { path: string[]; el: HTMLElement | null; x: number; y: number; byKey: boolean };

/** Whether the tree menu has anything to offer at `path`: a folder always (Cut, Copy); the top level only a Paste. */
export const treeMenuHasItems = (clip: HostClipboard, path: readonly string[]) =>
  path.length > 0 || pasteShown(clip.clip, { folder: path });

/** The folder tree's context menu: Cut and Copy on a folder, and Paste wherever a paste could work (P81). */
export function TreeMenu({
  at,
  open,
  onOpenChange,
  clip,
}: {
  at: TreeMenuAt | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  clip: HostClipboard;
}) {
  const popup = useRef<HTMLDivElement>(null);
  const path = at?.path ?? [];
  const sel = { hosts: [], folders: [path] };
  const rect = () => new DOMRect(at?.x ?? 0, at?.y ?? 0, 0, 0);
  return (
    <Menu.Root
      open={open}
      onOpenChange={onOpenChange}
      // Opened from the keyboard (no trigger to press): start on the first item, as a trigger's menu does.
      onOpenChangeComplete={(o) => {
        if (o && at?.byKey) popup.current?.querySelector<HTMLElement>('[role="menuitem"]')?.focus();
      }}
    >
      <Menu.Portal>
        <Menu.Positioner
          className="menu-pos"
          anchor={() => (at?.byKey && at.el ? at.el : { getBoundingClientRect: rect })}
          side="bottom"
          align="start"
          sideOffset={2}
          collisionPadding={4}
        >
          <Menu.Popup
            ref={popup}
            className="menu"
            aria-label={path.length ? `Actions for folder ${path.join("/")}` : "Folder actions"}
            finalFocus={() => (menuReplaced("tree") ? false : (at?.el ?? true))}
          >
            {at && (
              <ClipItems
                className="menu-item"
                onCut={path.length ? () => clip.cut(sel) : undefined}
                onCopy={path.length ? () => clip.copy(sel) : undefined}
                onPaste={pasteShown(clip.clip, { folder: path }) ? () => clip.paste(path) : undefined}
              />
            )}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
