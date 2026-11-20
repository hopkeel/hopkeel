let current: (() => void) | null = null;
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
