import type { IconName } from "./icons";

/**
 * Each menu action's leading icon (owner, 2026-12-05; A-08 "Menu items"). Every menu item takes its icon from here by
 * what it does, never from its words, so one action shows one glyph in every menu and rewording a label never changes
 * it. null: no glyph fits (A-08 rule 4); the item keeps its empty slot.
 */
export const MENU_ICON = {
  // Open and run
  connect: "play",
  open: null,
  openInNewTab: null,
  start: "play",
  resume: "play",
  stop: "stop",
  pause: "pause",
  retry: "refresh",
  restart: "refresh",
  refresh: "refresh",
  sync: "sync",
  // Change
  edit: "edit",
  rename: "edit",
  duplicate: null,
  settings: "settings",
  // Clipboard: Copy puts text or items on the clipboard; Copy to… and Move to… go to another vault.
  cut: "cut",
  copy: "copy",
  paste: "paste",
  copyLink: "link",
  copyTo: "copyTo",
  moveTo: "moveTo",
  selectAll: null,
  // Make
  add: "add",
  newFolder: "folderAdd",
  join: null,
  // Look
  view: "eye",
  fullScreen: "fullscreen",
  captureKeyboard: "keyboard",
  show: "eye",
  hide: "eyeOff",
  reveal: "reveal",
  find: "search",
  log: "list",
  upload: "upload",
  download: "download",
  // Tabs and panes
  pin: "pin",
  splitRight: "panelSplit",
  splitDown: "panelDown",
  pick: "grid",
  broadcast: null,
  movePane: null,
  close: "close",
  reopen: "undo",
  // Remove: delete, remove, discard, revoke, prune
  delete: "trash",
  clear: null,
  // No glyph fits: keys, members, review, extension and tab-strip actions
  none: null,
} as const satisfies Record<string, IconName | null>;
