import type { MouseEvent } from "react";
import { setSetting, useSettings } from "../state/tabs";
import { useUi } from "../state/ui";
import { ItemMenu, useItemMenu, type MenuItem } from "./ItemMenu";
import { reopenClosed, useClosedTabs } from "./sessionMarks";
import { MENU_ICON } from "./menuIcons";

/** Moves the session tabs to the other side (the strip menu, the palette and Settings all come here). */
export const flipTabMode = () => setSetting({ tabMode: useSettings.getState().tabMode === "top" ? "left" : "top" });
/** Settings › General, where Appearance › Tabs lives. */
export const openTabSettings = () => {
  useUi.setState({ settingsFocus: "tabs" });
  useUi.getState().openTool("tool:settings");
};

/**
 * The tab strip's own menu (right-click on its empty area, or on the left bar's): move the tabs, New tab, Reopen
 * closed tab (only when there is one, A-09), Tab settings…. Spread `onContextMenu` on the empty area and render `menu`.
 */
export function useStripMenu(onNew?: () => void) {
  const m = useItemMenu();
  const mode = useSettings((s) => s.tabMode);
  const closed = useClosedTabs((s) => s.tabs.length > 0);
  const items: MenuItem[] = [
    {
      id: "move",
      label: mode === "top" ? "Move tabs to the left" : "Move tabs to the top",
      icon: MENU_ICON.none,
      onClick: flipTabMode,
    },
    ...(onNew ? [{ id: "new", label: "New tab", icon: MENU_ICON.add, sep: true, onClick: onNew }] : []),
    ...(closed ? [{ id: "reopen", label: "Reopen closed tab", icon: MENU_ICON.reopen, onClick: reopenClosed }] : []),
    { id: "settings", label: "Tab settings…", icon: MENU_ICON.settings, sep: true, onClick: openTabSettings },
  ];
  return {
    /** Only the empty area: tabs, rows and buttons keep their own menus (or none). */
    onContextMenu: (e: MouseEvent<HTMLElement>) => {
      // Tabs and rows open their own menu; any other control has none, and never the browser's (A-09).
      if (e.target instanceof Element && e.target.closest('[role="tab"]')) return;
      if (e.target instanceof Element && e.target.closest('button, [role="separator"]')) return e.preventDefault();
      m.onContextMenu()(e);
    },
    menu: <ItemMenu m={m} items={items} menuLabel="Tab bar" />,
  };
}
