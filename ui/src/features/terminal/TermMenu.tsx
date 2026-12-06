import { sessionEditItems } from "../../app/editTargets";
import type { MenuItem } from "../../app/ItemMenu";
import { IS_MAC } from "../../app/platform";
import { keyOf } from "../../app/shortcuts";
import { ONE_PANE, paneMoves, splitPane, splitRefusal, usePanes } from "../panes/panes";
import { useSessions } from "../../state/sessions";
import { termActions } from "./termActions";
import { MENU_ICON } from "../../app/menuIcons";

/** Shown only where the key works today: macOS's ⌘C / ⌘V reach the webview's own copy and paste (A-06). */
const COPY_KEY = IS_MAC ? { kbd: "⌘C", keys: "Meta+C" } : {};
const PASTE_KEY = IS_MAC ? { kbd: "⌘V", keys: "Meta+V" } : {};
const FIND_KEY = { kbd: keyOf("Find in terminal"), keys: IS_MAC ? "Meta+F" : "Control+Shift+F" };

/**
 * A terminal's text menu (P97, A-09): clipboard first (Copy, Paste, Paste selection, Select all), then Clear and
 * Find…, then Edit host… (a saved host's, owner 2026-12-05), then the tab's Split right / Split down / Broadcast…, then
 * the pane's Move items. Built when the menu opens,
 * so Copy's state and the moves are current.
 */
export function termMenuItems(
  sessionId: string,
  tab: string | null,
  /** The terminal's input, where focus goes back after an editor opened from here (review M3). */
  input?: () => HTMLElement | null | undefined,
): MenuItem[] {
  const a = termActions(sessionId);
  if (!a) return [];
  const sel = a.hasSelection();
  // An idle or closed terminal drops input: Paste is left out there (A-09: only where it works).
  const up = useSessions.getState().sessions[sessionId]?.state === "up";
  const split = !!tab && usePanes.getState().trees[tab]?.kind === "split";
  const moves = tab ? paneMoves(tab, sessionId) : [];
  const full = tab ? splitRefusal(tab) : null;
  const editHost = sessionEditItems(useSessions.getState().sessions[sessionId]?.hostId, input).filter(
    (x) => x.id === "edit-host",
  );
  return [
    {
      id: "copy",
      label: "Copy",
      icon: MENU_ICON.copy,
      onClick: a.copy,
      ...COPY_KEY,
      ...(sel ? {} : { disabled: "Select text first." }),
    },
    ...(up ? [{ id: "paste", label: "Paste", icon: MENU_ICON.paste, onClick: a.paste, ...PASTE_KEY }] : []),
    ...(up && sel
      ? [{ id: "paste-sel", label: "Paste selection", icon: MENU_ICON.paste, onClick: a.pasteSelection }]
      : []),
    { id: "all", label: "Select all", icon: MENU_ICON.selectAll, onClick: a.selectAll },
    { id: "clear", label: "Clear", icon: MENU_ICON.clear, onClick: a.clear, sep: true },
    { id: "find", label: "Find…", icon: MENU_ICON.find, onClick: a.find, ...FIND_KEY },
    ...editHost.map((x) => ({ ...x, sep: true })),
    ...(tab
      ? [
          {
            id: "split-right",
            label: "Split right",
            icon: MENU_ICON.splitRight,
            onClick: () => void splitPane(tab, "row"),
            sep: true,
            ...(full ? { disabled: full } : {}),
          },
          {
            id: "split-down",
            label: "Split down",
            icon: MENU_ICON.splitDown,
            onClick: () => void splitPane(tab, "column"),
            ...(full ? { disabled: full } : {}),
          },
          {
            id: "bc",
            label: "Broadcast…",
            icon: MENU_ICON.broadcast,
            onClick: () => usePanes.setState({ picking: tab }),
            ...(split ? {} : { disabled: ONE_PANE }),
          },
        ]
      : []),
    ...moves.map((m, i) => (i === 0 ? { ...m, sep: true } : m)),
  ];
}
