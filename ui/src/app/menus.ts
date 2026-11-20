import type { MouseEvent } from "react";

let current: (() => void) | null = null;
// Base UI's internal backdrop (`utils/InternalBackdrop`): a full-window div marked for its outside-press detection.
const BACKDROP = "[role=presentation][data-base-ui-inert]";
// Set while a replaced menu closes, before the menu replacing it has mounted.
let replacing = false;

/** One menu open at a time: a menu that opens (a right-click's context menu, a ⋯ menu, the tree's or a tab's menu)
 * first closes the one opened before it, so a context menu never opens beside or under another. Pass the new menu's
 * own close; calling an old close again is harmless (it sets its menu closed). */
export function claimMenu(close: () => void) {
  const was = current;
  current = close;
  if (!was || was === close) return;
  replacing = true;
  setTimeout(() => (replacing = false));
  was();
}

/** For a closing menu's `finalFocus`: true when another menu replaced it. Focus then stays with that menu; moving it
 * back would close the new menu as focus leaving it. (A closing popup has no `data-open`.) */
export const menuReplaced = () => replacing || document.querySelector('[role="menu"][data-open]') !== null;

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
  claimMenu(() => {});
  const { clientX, clientY } = e;
  const under = document.elementsFromPoint?.(clientX, clientY).find((el) => !el.matches(BACKDROP));
  under?.dispatchEvent(
    new window.MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX, clientY }),
  );
  return true;
}
