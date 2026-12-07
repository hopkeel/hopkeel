import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { MENU_SETTINGS_EVENT } from "../bindings";
import { runCommand } from "../features/palette/commands";
import { shortcutHeld } from "./keyGuard";

/** The macOS app menu's Settings… ⌘, (F5). Mounted only in the unlocked shell, so locked or in setup it does nothing.
 * The native accelerator takes ⌘, before the page, so it keeps the page's own rule: not under a modal, an open menu
 * or with focus in the editor flyover. */
export function MenuSettings() {
  useEffect(() => {
    const un = listen(MENU_SETTINGS_EVENT, () => {
      if (!shortcutHeld()) runCommand("settings.open");
    });
    return () => void un.then((f) => f());
  }, []);
  return null;
}
