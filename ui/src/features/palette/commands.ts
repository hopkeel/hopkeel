import { IS_MAC } from "../../app/platform";
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { openEditor, resetOnLock, setCardsOpen, toggleRail, useUi } from "../../state/ui";
import { getTheme, setTheme, type ThemeChoice } from "../../theme/theme";

export type Command = {
  id: string;
  title: string;
  keywords: string[];
  shortcut?: string;
  run: () => void | Promise<unknown>;
};

const registry = new Map<string, Command>();
/** Re-registering an id replaces the entry. */
export const registerCommand = (c: Command) => void registry.set(c.id, c);
export const listCommands = () => [...registry.values()];

/** Opens the rail if needed, then the Cards… checklist of the active tab, if that tab has a rail (Hosts or a session). */
export const showCards = () => {
  const { active } = useUi.getState();
  if (active !== "hosts" && !Object.prototype.hasOwnProperty.call(useSessions.getState().sessions, active)) return;
  if (!useUi.getState().railOpen) toggleRail();
  setCardsOpen(active);
};

const CYCLE: ThemeChoice[] = ["system", "light", "dark"];

registerCommand({
  id: "host.new",
  title: "New host",
  keywords: ["add", "create", "server"],
  run: () => openEditor("host"),
});
registerCommand({
  id: "identity.new",
  title: "New identity",
  keywords: ["add", "create", "keychain", "login"],
  run: () => openEditor("identity"),
});
registerCommand({
  id: "import.ssh",
  title: "Import ~/.ssh/config",
  keywords: ["ssh", "config", "openssh"],
  run: () => openEditor("import"),
});
registerCommand({
  id: "vault.lock",
  title: "Lock vault",
  keywords: ["lock", "secure", "passphrase"],
  run: async () => {
    await commands.lock();
    // Locking ends every backend session; drop host data so nothing shows behind the unlock screen.
    useSessions.setState({ sessions: {} });
    useHosts.setState({
      hosts: [],
      views: [],
      recent: [],
      identities: [],
      keys: [],
      vault: null,
      loadErrors: [],
      error: null,
    });
    resetOnLock();
    useUi.getState().onLocked();
  },
});
registerCommand({
  id: "theme.toggle",
  title: "Toggle theme",
  keywords: ["dark", "light", "appearance"],
  run: () => setTheme(CYCLE[(CYCLE.indexOf(getTheme()) + 1) % CYCLE.length] ?? "system"),
});
registerCommand({
  id: "tab.close",
  title: "Close tab",
  keywords: ["session", "disconnect"],
  shortcut: IS_MAC ? "⌘W" : "Ctrl+W",
  run: () => {
    const { active, closeTab } = useUi.getState();
    closeTab(active);
  },
});
registerCommand({
  id: "rail.toggle",
  title: "Toggle rail",
  keywords: ["sidebar", "info", "host"],
  shortcut: IS_MAC ? "⌘I" : "Ctrl+Alt+I",
  run: toggleRail,
});
registerCommand({
  id: "rail.cards",
  title: "Show hidden cards",
  keywords: ["rail", "cards", "sidebar", "restore"],
  run: showCards,
});
