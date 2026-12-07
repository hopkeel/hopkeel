import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { MENU_SETTINGS_EVENT } from "../bindings";
import { useUi } from "../state/ui";

/** The macOS app menu's Settings… ⌘, (F5). Mounted only in the unlocked shell, so locked or in setup it does nothing. */
export function MenuSettings() {
  useEffect(() => {
    const un = listen(MENU_SETTINGS_EVENT, () => useUi.getState().openTool("tool:settings"));
    return () => void un.then((f) => f());
  }, []);
  return null;
}
