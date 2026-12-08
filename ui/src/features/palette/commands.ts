import { keyOf } from "../../app/shortcuts";
import { startTour } from "../onboarding/tourStore";
import { reopenClosed, useClosedTabs, useUnseen } from "../../app/sessionMarks";
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { copyCode } from "../totp/useTotpCode";
import { openLocal } from "../local/local";
import { hasTab, isTabPinned, useSessions } from "../../state/sessions";
import { focusPane, focusedOf, leaves, routePaneOf, splitPane, splitRefusal, usePanes } from "../panes/panes";
import { FILES_NOTE, PICK_KEY, RAIL_NOTE, togglePick, viewShown } from "../split/split";
import { useSnippets } from "../../state/snippets";
import { useTunnels } from "../tunnels/store";
import { openRunDialog, useRuns } from "../snippets/runs";
import { setSetting, suspendTabs, useSettings } from "../../state/tabs";
import { openEditor, requestEditor, resetOnLock, setCardsOpen, toggleRail, useUi } from "../../state/ui";
import { listSideViews, type SideViewCtx } from "../sidepane/views";
import { addView, sideCtxFor, togglePane } from "../sidepane/useSidePane";
import { getTheme, setTheme, type ThemeChoice } from "../../theme/theme";
import { clipActions, KEYS as CLIP_KEYS } from "../hosts/clipboard";
import { browseFiles } from "../files/register";
import { FILES_VIEW } from "../files/useSftp";
import { termActions, type TermActions } from "../terminal/termActions";
import { openSyncCenter } from "../vaults/center/store";
import { changes } from "../vaults/center/words";
import { runSyncNow, setPaused } from "../vaults/sync";
import { canSync } from "../vaults/vaultActions";
import { vaultCommands } from "./vaultCommands";

export type Command = {
  id: string;
  /** The palette heading it is listed under; "Actions" when left out. */
  group?: "Vaults" | "Members" | "Devices and recovery";
  title: string;
  keywords: string[];
  shortcut?: string;
  run: () => void | Promise<unknown>;
  /** Shown but not runnable while this returns true. */
  disabled?: () => boolean;
  /** Dim text after the title: why it is greyed out (P88), or what it will act on. */
  note?: () => string | undefined;
  /** Left out of the list while this returns true (it can't work here, A-09). */
  hidden?: () => boolean;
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
/** Runs a registered command by id, unless it is greyed out or left out here (app shortcuts come through this). */
export const runCommand = (id: string) => {
  const c = registry.get(id);
  if (c && !c.disabled?.() && !c.hidden?.()) void c.run();
};
/** "Pause sync for <vault>", one per vault that syncs now (built on each listing: vaults come and go). */
const pauseCommands = (): Command[] =>
  useHosts
    .getState()
    .vaults.filter(canSync)
    .map((v) => ({
      id: `sync.pause.${v.id}`,
      title: `Pause sync for ${v.name}`,
      keywords: ["sync", "vault", "stop"],
      run: () => setPaused(v.id, true),
    }));
export const listCommands = () =>
  [...registry.values(), ...viewCommands(), ...pauseCommands(), ...vaultCommands()].filter((c) => !c.hidden?.());

/** Opens the rail if needed, then the Cards… checklist of the active tab, if that tab has a rail (Hosts or a session). */
export const showCards = () => {
  const { active } = useUi.getState();
  if (active !== "hosts" && !hasTab(useSessions.getState().sessions, active)) return;
  if (!useUi.getState().railOpen) toggleRail();
  setCardsOpen(active);
};

const CYCLE: ThemeChoice[] = ["system", "light", "dark"];

registerCommand({
  id: "host.new",
  title: "New host",
  keywords: ["add", "create", "server"],
  shortcut: keyOf("New host"),
  run: () => openEditor("host"),
});
registerCommand({
  id: "editor.focus",
  title: "Focus the editor",
  keywords: ["flyover", "host", "identity", "folder", "switch"],
  shortcut: keyOf("Focus the editor"),
  disabled: () => useUi.getState().editor === null,
  // After the palette has closed and handed focus back.
  run: () => void requestAnimationFrame(() => document.querySelector<HTMLElement>(".flyover")?.focus()),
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
// Task 10b: both open the Add team vault flyover, in its Clone or Create mode.
for (const [id, title, mode] of [
  ["vault.add", "Add team vault", "clone"],
  ["vault.new", "New team vault", "create"],
] as const)
  registerCommand({
    id,
    title,
    keywords: ["team", "shared", "git", "repository", mode === "clone" ? "clone" : "create"],
    run: () => requestEditor({ kind: "vault", mode }),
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
  id: "run.selected",
  title: "Run on selected hosts…",
  keywords: ["command", "many", "multi", "batch", "exec"],
  disabled: () => useRuns.getState().selected.length === 0,
  run: () => openRunDialog(useRuns.getState().selected),
});
// P87: the Hosts tab's Cut / Copy / Paste, so their shortcuts can be found (A-06).
for (const [k, title, key, what] of [
  ["cut", "Cut", "x", "move"],
  ["copy", "Copy", "c", "duplicate"],
  ["paste", "Paste", "v", "move duplicate"],
] as const)
  registerCommand({
    id: `hosts.${k}`,
    title,
    keywords: ["clipboard", "host", "folder", what],
    shortcut: CLIP_KEYS[key],
    hidden: () => useUi.getState().active !== "hosts" || !clipActions()[k],
    run: () => clipActions()[k]?.(),
  });
registerCommand({
  id: "help.tour",
  title: "Show me around",
  keywords: ["tour", "help", "start", "guide", "welcome"],
  run: () => startTour(false),
});
registerCommand({
  id: "import.ssh",
  title: "Import ~/.ssh/config",
  keywords: ["ssh", "config", "openssh"],
  run: () => openEditor("import"),
});
registerCommand({
  id: "export.ssh",
  title: "Export to ssh_config…",
  keywords: ["ssh", "config", "openssh", "hosts", "save"],
  disabled: () => useRuns.getState().selected.length === 0,
  run: () => openEditor("export"),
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
      // The next restore must use this unlock's list, never the one from before the lock.
      vaults: [],
      // Nothing shows behind the unlock screen; the last vault comes back after unlock (owner R4).
      navVault: null,
      loadErrors: [],
      error: null,
      loaded: false,
    });
    useSnippets.setState({ snippets: [] });
    // The tab bar's memory of closed and finished tabs goes with the sessions.
    useClosedTabs.setState({ tabs: [] });
    useUnseen.setState({ tabs: [] });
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
// F13: devices and the recovery key, from anywhere.
registerCommand({
  id: "device.add",
  group: "Devices and recovery",
  title: "Add a device…",
  keywords: ["device", "computer", "pair", "laptop", "phone", "new"],
  run: () => requestEditor({ kind: "device" }),
});
registerCommand({
  id: "device.list",
  group: "Devices and recovery",
  title: "Devices",
  keywords: ["device", "computer", "revoke", "rename", "fingerprint"],
  run: () => {
    useUi.setState({ settingsFocus: "devices" });
    useUi.getState().openTool("tool:settings");
  },
});
registerCommand({
  id: "recovery.key",
  group: "Devices and recovery",
  title: "Recovery key…",
  keywords: ["recovery", "key", "lost", "forgot", "passphrase", "security"],
  run: () => {
    useUi.setState({ settingsFocus: "security" });
    useUi.getState().openTool("tool:settings");
  },
});
registerCommand({
  id: "recovery.regenerate",
  group: "Devices and recovery",
  title: "Make a new recovery key…",
  keywords: ["recovery", "key", "regenerate", "new", "security"],
  run: () => {
    useUi.setState({ settingsFocus: "regenerate" });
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
  shortcut: keyOf("Close tab"),
  run: () => {
    const { active, closeTab } = useUi.getState();
    closeTab(active);
  },
  disabled: () => isTabPinned(useSessions.getState().sessions, useUi.getState().active),
});
registerCommand({
  id: "settings.open",
  title: "Settings",
  keywords: ["preferences", "options", "general", "restore", "tabs", "about", "shortcuts", "keyboard"],
  shortcut: keyOf("Settings"),
  run: () => useUi.getState().openTool("tool:settings"),
});
// Owner 2026-11-23 (M3SyncCenter): the Sync center and syncing every vault.
registerCommand({
  id: "sync.center",
  title: "Open sync center",
  keywords: ["sync", "send", "review", "changes", "vaults", "ready to send"],
  note: () => {
    const parts = useHosts
      .getState()
      .vaults.flatMap((v) => [
        v.ready_to_send ? `${changes(v.ready_to_send)} to send in ${v.name}` : "",
        v.unverified ? `${changes(v.unverified)} to review in ${v.name}` : "",
      ])
      .filter(Boolean);
    return parts.length ? parts.join(", ") : "Nothing waits for you";
  },
  run: () => openSyncCenter(),
});
registerCommand({
  id: "sync.all",
  title: "Sync all vaults now",
  keywords: ["sync", "vaults", "fetch", "send"],
  disabled: () => !useHosts.getState().vaults.some(canSync),
  run: () =>
    Promise.all(
      useHosts
        .getState()
        .vaults.filter(canSync)
        .map((v) => runSyncNow(v.id)),
    ),
});
// Owner R1: the tab mode and the left bar, as the strip menu and Settings › Appearance › Tabs offer them.
const tabMode = () => useSettings.getState().tabMode;
registerCommand({
  id: "tabs.left",
  title: "Move tabs to the left",
  keywords: ["tabs", "sidebar", "layout", "appearance"],
  hidden: () => tabMode() === "left",
  run: () => setSetting({ tabMode: "left" }),
});
registerCommand({
  id: "tabs.top",
  title: "Move tabs to the top",
  keywords: ["tabs", "layout", "appearance"],
  hidden: () => tabMode() === "top",
  run: () => setSetting({ tabMode: "top" }),
});
registerCommand({
  id: "tabs.reopen",
  title: "Reopen closed tab",
  keywords: ["tabs", "undo", "restore", "session"],
  hidden: () => useClosedTabs.getState().tabs.length === 0,
  run: reopenClosed,
});
registerCommand({
  id: "tabs.collapse",
  title: "Collapse or expand the tab bar",
  keywords: ["tabs", "sidebar", "left"],
  shortcut: keyOf("Collapse or expand the tab bar"),
  hidden: () => tabMode() === "top",
  run: () => setSetting({ barCollapsed: !useSettings.getState().barCollapsed }),
});
registerCommand({
  id: "rail.toggle",
  title: "Toggle rail",
  keywords: ["sidebar", "info", "host"],
  shortcut: keyOf("Toggle rail"),
  // A split view's panes have no rail: the key says why (App), the palette greys it.
  disabled: viewShown,
  note: () => (viewShown() ? RAIL_NOTE : undefined),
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
  const hostId = useSessions.getState().sessions[focusedOf(useUi.getState().active) ?? ""]?.target.hostId;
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
  const s = useSessions.getState().sessions[routePaneOf(active) ?? ""];
  return s ? sideCtxFor(active, s) : null;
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

/** What Browse files acts on: the active tab's SSH session once it is up ("down" before: Files has no route yet, so
 * the pane would open empty), or on Hosts its one selected host. Never a local tab. */
const browseTarget = () => {
  const { active } = useUi.getState();
  if (active === "hosts") {
    const { selected } = useRuns.getState();
    const host = selected.length === 1 ? useHosts.getState().hosts.find((h) => h.id === selected[0]) : undefined;
    return host ? ({ kind: "host", host } as const) : null;
  }
  const s = useSessions.getState().sessions[routePaneOf(active) ?? ""];
  if (!s || s.target.local) return null;
  const ctx = sideCtxFor(active, s);
  return ctx.route ? ({ kind: "tab", ctx, title: s.title } as const) : ({ kind: "down" } as const);
};
registerCommand({
  id: "files.browse",
  title: "Browse files for this host",
  keywords: ["sftp", "files", "side pane", "upload", "download"],
  shortcut: keyOf("Browse files for this host"),
  disabled: () => {
    const t = browseTarget();
    return !t || t.kind === "down" || viewShown();
  },
  note: () => {
    const t = browseTarget();
    if (viewShown()) return FILES_NOTE;
    if (!t) return "Open or select a host first";
    if (t.kind === "down") return "Connect to this host first";
    return t.kind === "host" ? t.host.label : t.title;
  },
  run: () => {
    const t = browseTarget();
    if (t?.kind === "host") browseFiles(t.host.id, t.host.label);
    else if (t?.kind === "tab") addView(t.ctx, FILES_VIEW);
  },
});

/** The active tab, when it is a terminal tab. */
const activeTab = () => {
  const { active } = useUi.getState();
  return hasTab(useSessions.getState().sessions, active) ? active : null;
};
const isSplit = () => {
  const tab = activeTab();
  return !!tab && usePanes.getState().trees[tab]?.kind === "split";
};
for (const [dir, side] of [
  ["row", "right"],
  ["column", "down"],
] as const)
  registerCommand({
    id: `pane.split.${side}`,
    title: `Split ${side}`,
    keywords: ["pane", "split", "terminal"],
    disabled: () => {
      const tab = activeTab();
      return !tab || !!splitRefusal(tab);
    },
    note: () => {
      const tab = activeTab();
      return (tab && splitRefusal(tab)) || undefined;
    },
    run: () => {
      const tab = activeTab();
      if (tab) splitPane(tab, dir);
    },
  });
registerCommand({
  id: "split.pick",
  title: "Pick or unpick this tab for split view",
  keywords: ["split", "view", "screen", "panes", "vaults", "layout", "select"],
  shortcut: PICK_KEY,
  disabled: () => !activeTab(),
  run: () => {
    const tab = activeTab();
    if (tab) togglePick(tab);
  },
});
registerCommand({
  id: "pane.broadcast",
  title: "Broadcast…",
  keywords: ["pane", "split", "type", "send", "all", "multiple"],
  disabled: () => !isSplit(),
  run: () => usePanes.setState({ picking: activeTab() }),
});
/** The focused pane's terminal on the active tab: its text menu's actions, also here so they are never menu-only (A-09). */
const activeTerm = () => {
  const tab = activeTab();
  return tab ? termActions(focusedOf(tab) ?? tab) : undefined;
};
const activeUp = () => {
  const tab = activeTab();
  return !!tab && useSessions.getState().sessions[focusedOf(tab) ?? tab]?.state === "up";
};
for (const [id, title, act] of [
  ["copy", "Copy terminal selection", "copy"],
  ["paste", "Paste into terminal", "paste"],
  ["all", "Select all in terminal", "selectAll"],
  ["clear", "Clear terminal", "clear"],
] as const satisfies readonly (readonly [string, string, keyof TermActions])[])
  registerCommand({
    id: `term.${id}`,
    title,
    keywords: ["terminal", "clipboard", "text"],
    // Paste only into a terminal that is up: an idle or closed one drops input.
    hidden: () => !activeTerm() || (id === "paste" && !activeUp()),
    ...(id === "copy"
      ? {
          disabled: () => !activeTerm()?.hasSelection(),
          note: () => (activeTerm()?.hasSelection() ? undefined : "Select text first"),
        }
      : {}),
    run: () => activeTerm()?.[act](),
  });
registerCommand({
  id: "pane.focus",
  title: "Focus next pane",
  keywords: ["pane", "split", "move", "switch"],
  // Inside a split tab's terminal, Alt+arrow moves to the pane on that side.
  shortcut: keyOf("Focus next pane"),
  disabled: () => !isSplit(),
  run: () => {
    const tab = activeTab();
    const tree = tab ? usePanes.getState().trees[tab] : undefined;
    if (!tab || !tree) return;
    const ids = leaves(tree);
    const next = ids[(ids.indexOf(focusedOf(tab) ?? "") + 1) % ids.length];
    if (next) focusPane(tab, next, true);
  },
});
