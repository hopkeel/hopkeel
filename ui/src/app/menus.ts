import { useEffect, useId, useState, type MouseEvent } from "react";

// The open menu: its key and how to close it.
let current: { key: string; close: () => void } | null = null;
// Base UI's internal backdrop (`utils/InternalBackdrop`): a full-window div marked for its outside-press detection.
const BACKDROP = "[role=presentation][data-base-ui-inert]";

/** One menu open at a time: a menu that opens (a right-click's context menu, a ⋯ menu, the tree's or a tab's menu)
 * first closes the one opened before it, so a context menu never opens beside or under another. `key` names the menu
 * (stable across renders); `close` closes it. */
export function claimMenu(key: string, close: () => void) {
  const was = current;
  current = { key, close };
  if (was && was.key !== key) was.close();
}

/** A menu closed itself (Esc, an item, an outside press): it no longer holds the registry. */
export function releaseMenu(key: string) {
  if (current?.key === key) current = null;
}

/** For a closing menu's `finalFocus`: true when another menu replaced it. Focus then stays with that menu; moving it
 * back would close the new menu as focus leaving it. */
export const menuReplaced = (key: string) => current !== null && current.key !== key;

/** A ⋯ menu in the registry: spread `root` on Menu.Root and pass `finalFocus` to Menu.Popup (back to the trigger,
 * unless another menu replaced it). `onOpen` runs as it opens. */
export function useMenu(onOpen?: () => void) {
  const key = useId();
  const [open, setOpen] = useState(false);
  // R-05: a menu unmounted while open (its row deleted, its tab closed) gives the registry back.
  useEffect(() => () => releaseMenu(key), [key]);
  const onOpenChange = (o: boolean) => {
    if (o) {
      claimMenu(key, () => setOpen(false));
      onOpen?.();
    } else releaseMenu(key);
    setOpen(o);
  };
  return { root: { open, onOpenChange }, finalFocus: () => !menuReplaced(key) };
}

/** A right-click that reached `onContextMenu` through an open menu's full-window backdrop: Base UI renders the
 * backdrop in a portal inside the menu's React tree, so React bubbles the event to the row or tree that owns the old
 * menu, wherever the pointer is. Closes the open menu and re-sends the right-click to what is under the pointer
 * below the backdrop. True when the event came through a portal; the handler then does nothing itself. */
export function viaBackdrop(e: MouseEvent<Element>): boolean {
  const t = e.target;
  if (!(t instanceof Element) || e.currentTarget.contains(t)) return false;
  e.preventDefault();
  e.stopPropagation();
  // Inside the open menu's own popup: nothing to open there.
  if (!t.matches(BACKDROP)) return true;
  const was = current;
  current = null;
  was?.close();
  const { clientX, clientY } = e;
  const under = document.elementsFromPoint?.(clientX, clientY).find((el) => !el.matches(BACKDROP));
  under?.dispatchEvent(
    new window.MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX, clientY }),
  );
  return true;
}
