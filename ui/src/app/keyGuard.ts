import { OPEN_DIALOG } from "../features/prompts/dialog";

export const OPEN_MENU = '[role="menu"][data-open]';

/** Whether an app shortcut must leave the key alone: a modal or a menu is open, or `target` (the key's target, or
 * the focus for a native menu accelerator) is in the editor flyover. Shared by the in-page keys and the macOS menu. */
export const shortcutHeld = (target: EventTarget | null = document.activeElement): boolean =>
  !!document.querySelector(`${OPEN_DIALOG}, ${OPEN_MENU}`) ||
  (target instanceof Element && !!target.closest(".flyover"));
