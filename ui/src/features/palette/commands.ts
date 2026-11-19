import { IS_MAC } from "../../app/platform";
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { copyCode } from "../totp/useTotpCode";
import { openLocal } from "../local/local";
import { useSessions } from "../../state/sessions";
import { useSnippets } from "../../state/snippets";
import { useTunnels } from "../tunnels/store";
import { suspendTabs } from "../../state/tabs";
import { openEditor, resetOnLock, setCardsOpen, toggleRail, useUi } from "../../state/ui";
import { listSideViews, type SideViewCtx } from "../sidepane/views";
import { addView, togglePane } from "../sidepane/useSidePane";
import { getTheme, setTheme, type ThemeChoice } from "../../theme/theme";

export type Command = {
  id: string;
  title: string;
  keywords: string[];
  shortcut?: string;
  run: () => void | Promise<unknown>;
  /** Shown but not runnable while this returns true. */
  disabled?: () => boolean;
};

const registry = new Map<string, Command>();
/** Re-registering an id replaces the entry. */
export const registerCommand = (c: Command) => void registry.set(c.id, c);
/** One "Add view: <title>" per registered view (views register after commands, so these are built on each listing). */
const viewCommands = (): Command[] =>
  listSideViews().map((v) => ({
    id: `views.add.${v.id}`,
    title: `Add view: ${v.title}`,
    keywords: ["side pane", ...(v.provider ? [v.provider] : [])],
    disabled: () => {
      const ctx = sideCtx();
      return !ctx || !(v.available?.(ctx) ?? true);
    },
    run: () => {
      const ctx = sideCtx();
      if (ctx) addView(ctx, v.id);
    },
  }));
export const listCommands = () => [...registry.values(), ...viewCommands()];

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
  id: "local.open",
  title: "Open local terminal",
  keywords: ["this device", "shell", "terminal", "local", "console"],
  run: () => void openLocal(),
});
registerCommand({
  id: "identity.new",
  title: "New identity",
  keywords: ["add", "create", "keychain", "login"],
  run: () => openEditor("identity"),
});
registerCommand({
  id: "snippets.open",
  title: "Snippets",
  keywords: ["commands", "saved", "template", "manage"],
  run: () => useUi.getState().openTool("tool:snippets"),
});
registerCommand({
  id: "tunnels.open",
  title: "Tunnels",
  keywords: ["forward", "port", "socks", "proxy", "manage"],
  run: () => useUi.getState().openTool("tool:tunnels"),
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
    // Save the open tabs and stop saving first: the cleared session list must not overwrite them (they restore after unlock).
    suspendTabs();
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
      loaded: false,
    });
    useSnippets.setState({ snippets: [] });
    // Lock stopped every run in the backend.
    useTunnels.setState({ rows: [], confirm: null, failed: {} });
    resetOnLock();
    useUi.getState().onLocked();
  },
});
registerCommand({
  id: "vault.passphrase",
  title: "Change passphrase…",
  keywords: ["password", "passphrase", "security", "vault"],
  run: () => {
    useUi.setState({ settingsFocus: "passphrase" });
    useUi.getState().openTool("tool:settings");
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
  disabled: () => useSessions.getState().sessions[useUi.getState().active]?.pinned === true,
});
registerCommand({
  id: "settings.open",
  title: "Settings",
  keywords: ["preferences", "options", "general", "restore", "tabs", "about"],
  run: () => useUi.getState().openTool("tool:settings"),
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

/** The active tab's saved host id, when that host resolves a one-time code. */
const activeTotpHost = () => {
  const hostId = useSessions.getState().sessions[useUi.getState().active]?.target.hostId;
  return useHosts.getState().hosts.find((h) => h.id === hostId && h.totp)?.id ?? null;
};
registerCommand({
  id: "totp.copy",
  title: "Copy one-time code",
  keywords: ["totp", "otp", "2fa", "verification", "code", "clipboard"],
  run: async () => {
    const hostId = activeTotpHost();
    if (!hostId) return;
    const c = await commands.totpCode({ type: "Host", value: hostId });
    if (c) await copyCode(c.code);
  },
  disabled: () => activeTotpHost() === null,
});

/** The active session tab's side pane context, or null on Hosts and tool tabs. */
const sideCtx = (): SideViewCtx | null => {
  const { active } = useUi.getState();
  const s = useSessions.getState().sessions[active];
  if (!s) return null;
  const route = !s.target.local && s.state === "up" && s.backendId ? { Session: s.backendId } : null;
  return { tabId: active, hostId: s.hostId, backendId: s.backendId, route };
};
registerCommand({
  id: "views.toggle",
  title: "Toggle views",
  keywords: ["side pane", "files", "sidebar", "panel"],
  disabled: () => !sideCtx(),
  run: () => {
    const ctx = sideCtx();
    if (ctx) togglePane(ctx);
  },
});
