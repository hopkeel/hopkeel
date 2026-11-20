import type { MenuItem } from "../../app/ItemMenu";
import { IS_MAC } from "../../app/platform";
import { keyOf } from "../../app/shortcuts";
import { paneMoves, splitPane, usePanes } from "../panes/panes";
import { termActions } from "./termActions";

/** Shown only where the key works today: macOS's ⌘C / ⌘V reach the webview's own copy and paste (A-06). */
const COPY_KEY = IS_MAC ? { kbd: "⌘C", keys: "Meta+C" } : {};
const PASTE_KEY = IS_MAC ? { kbd: "⌘V", keys: "Meta+V" } : {};
const FIND_KEY = { kbd: keyOf("Find in terminal"), keys: IS_MAC ? "Meta+F" : "Control+Shift+F" };

/**
 * A terminal's text menu (P97, A-09): clipboard first (Copy, Paste, Paste selection, Select all), then Clear and
 * Find…, then the tab's Split right / Split down / Broadcast…, then the pane's Move items. Built when the menu opens,
 * so Copy's state and the moves are current.
 */
export function termMenuItems(sessionId: string, tab: string | null): MenuItem[] {
  const a = termActions(sessionId);
  if (!a) return [];
  const sel = a.hasSelection();
  const split = !!tab && usePanes.getState().trees[tab]?.kind === "split";
  const moves = tab ? paneMoves(tab, sessionId) : [];
  return [
    { id: "copy", label: "Copy", onClick: a.copy, ...COPY_KEY, ...(sel ? {} : { disabled: "Select text first." }) },
    { id: "paste", label: "Paste", onClick: a.paste, ...PASTE_KEY },
    ...(sel ? [{ id: "paste-sel", label: "Paste selection", onClick: a.pasteSelection }] : []),
    { id: "all", label: "Select all", onClick: a.selectAll },
    { id: "clear", label: "Clear", onClick: a.clear, sep: true },
    { id: "find", label: "Find…", onClick: a.find, ...FIND_KEY },
    ...(tab
      ? [
          { id: "split-right", label: "Split right", onClick: () => void splitPane(tab, "row"), sep: true },
          { id: "split-down", label: "Split down", onClick: () => void splitPane(tab, "column") },
          {
            id: "bc",
            label: "Broadcast…",
            onClick: () => usePanes.setState({ picking: tab }),
            ...(split ? {} : { disabled: "The tab has one pane; split it first." }),
          },
        ]
      : []),
    ...moves.map((m, i) => (i === 0 ? { ...m, sep: true } : m)),
  ];
}
