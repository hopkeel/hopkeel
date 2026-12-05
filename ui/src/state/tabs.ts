// Device-local tab restore and the General settings. Never the vault: only host ids and quick targets are stored.
import { create } from "zustand";
import { LOCAL_DEFAULTS, toLocalSettings, type LocalSettings } from "../features/local/localSettings";
import { notify } from "../features/notify/store";
import { isStorableQuick } from "../features/palette/quick";
import { isThemeSetting, type TermThemeSetting } from "../features/terminal/themes";
import { useHosts } from "./hosts";
import { focusedOf, leaves, treeFor, usePanes } from "../features/panes/panes";
import {
  LOCAL_TITLE,
  isTabPinned,
  tabIds,
  useSessions,
  type RemoteTarget,
  type Restored,
  type Session,
} from "./sessions";
import { setActive, useUi } from "./ui";

export type ConnectMode = "lazy" | "eager";
/** termTheme: the device-wide terminal theme default; a host or folder pin overrides it. local: the local terminal. */
export type Settings = {
  restoreTabs: boolean;
  connectRestored: ConnectMode;
  termTheme: TermThemeSetting;
  local: LocalSettings;
  /** Show the running program's title in session tabs (and the route card and rail). */
  programTitles: boolean;
  /** Run the read-only OS probe once per connection; a host or folder can override it. */
  detectOs: boolean;
  /** Reconnect (2 s, 4 s … 30 s, six tries) when a connection drops; never after a clean exit or a refused login. */
  autoReconnect: boolean;
  /** Ask before pasting text with a line break into a terminal (a PROD host always asks). */
  pasteAsk: boolean;
  /** Saved host ids whose multi-line pastes no longer ask ("Don't ask again for this host"). */
  pasteSkip: readonly string[];
  /** Copy a terminal selection as the mouse button is released. */
  copyOnSelect: boolean;
  /** Right-click in a terminal pastes; Shift+right-click opens the terminal's menu. */
  rightClickPaste: boolean;
  /** Join character sequences such as => into one glyph (the font's ligatures). */
  ligatures: boolean;
  /** Where the session tabs sit (Settings › Appearance › Tabs). */
  tabMode: TabMode;
  /** Left mode: the bar's width in px (BAR_MIN–BAR_MAX), its collapsed state and its two options. */
  barWidth: number;
  barCollapsed: boolean;
  expandOnHover: boolean;
  groupByVault: boolean;
  /** Vault id → its colour (a `#rrggbb` from the vault palette), handed out on first sight (vaults/colours.ts). */
  vaultColours: Readonly<Record<string, string>>;
  /** The vault last opened in view on this device (null: Personal); it comes back after lock and restart. */
  lastVault: string | null;
  /** Tell me when a long command finishes in a tab I'm not looking at (Task 21). */
  finishedNotices: boolean;
};
export type TabMode = "top" | "left";
export const BAR_MIN = 220;
export const BAR_MAX = 420;
export const BAR_DEFAULT = 300;
export const clampBar = (w: number) => Math.round(Math.min(BAR_MAX, Math.max(BAR_MIN, w)));
/** A remote desktop tab is saved by its server and connection ids and their names only (M3b): never a token. */
type SavedRemote = { kind: "remote"; title: string } & RemoteTarget;
export type SavedTab = (
  { kind: "host"; hostId: string } | { kind: "quick"; target: string } | { kind: "local" } | SavedRemote
) & {
  pinned: boolean;
};
export type SavedTabs = { tabs: SavedTab[]; active: number | null };

export const SETTINGS_KEY = "hopkeel.settings.v1";
export const TABS_KEY = "hopkeel.tabs.v1";
const DEFAULTS: Settings = {
  restoreTabs: true,
  connectRestored: "lazy",
  termTheme: "follow",
  local: LOCAL_DEFAULTS,
  programTitles: true,
  detectOs: true,
  autoReconnect: false,
  pasteAsk: true,
  pasteSkip: [],
  copyOnSelect: false,
  rightClickPaste: false,
  ligatures: false,
  tabMode: "top",
  barWidth: BAR_DEFAULT,
  barCollapsed: false,
  expandOnHover: true,
  groupByVault: false,
  vaultColours: {},
  lastVault: null,
  finishedNotices: true,
};
const HEX = /^#[0-9a-f]{6}$/i;
const toColours = (v: unknown): Record<string, string> =>
  isRecord(v)
    ? Object.fromEntries(
        Object.entries(v).filter((e): e is [string, string] => typeof e[1] === "string" && HEX.test(e[1])),
      )
    : {};
const bool = (v: unknown, d: boolean) => (typeof v === "boolean" ? v : d);
const EMPTY: SavedTabs = { tabs: [], active: null };

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const readJson = (key: string): unknown => {
  const raw = localStorage.getItem(key);
  return raw ? JSON.parse(raw) : null;
};

export function readSettings(): Settings {
  try {
    const p = readJson(SETTINGS_KEY);
    if (!isRecord(p)) return DEFAULTS;
    return {
      restoreTabs: typeof p.restoreTabs === "boolean" ? p.restoreTabs : DEFAULTS.restoreTabs,
      connectRestored: p.connectRestored === "eager" ? "eager" : "lazy",
      termTheme: isThemeSetting(p.termTheme) ? p.termTheme : DEFAULTS.termTheme,
      local: toLocalSettings(p.local),
      programTitles: typeof p.programTitles === "boolean" ? p.programTitles : DEFAULTS.programTitles,
      detectOs: typeof p.detectOs === "boolean" ? p.detectOs : DEFAULTS.detectOs,
      autoReconnect: typeof p.autoReconnect === "boolean" ? p.autoReconnect : DEFAULTS.autoReconnect,
      pasteAsk: typeof p.pasteAsk === "boolean" ? p.pasteAsk : DEFAULTS.pasteAsk,
      pasteSkip: Array.isArray(p.pasteSkip)
        ? [...new Set(p.pasteSkip.filter((x): x is string => typeof x === "string"))]
        : [],
      copyOnSelect: typeof p.copyOnSelect === "boolean" ? p.copyOnSelect : DEFAULTS.copyOnSelect,
      rightClickPaste: typeof p.rightClickPaste === "boolean" ? p.rightClickPaste : DEFAULTS.rightClickPaste,
      ligatures: typeof p.ligatures === "boolean" ? p.ligatures : DEFAULTS.ligatures,
      tabMode: p.tabMode === "left" ? "left" : "top",
      barWidth: typeof p.barWidth === "number" && Number.isFinite(p.barWidth) ? clampBar(p.barWidth) : BAR_DEFAULT,
      barCollapsed: bool(p.barCollapsed, DEFAULTS.barCollapsed),
      expandOnHover: bool(p.expandOnHover, DEFAULTS.expandOnHover),
      groupByVault: bool(p.groupByVault, DEFAULTS.groupByVault),
      vaultColours: toColours(p.vaultColours),
      lastVault: typeof p.lastVault === "string" && p.lastVault ? p.lastVault : null,
      finishedNotices: bool(p.finishedNotices, DEFAULTS.finishedNotices),
    };
  } catch {
    return DEFAULTS;
  }
}
export const useSettings = create<Settings>(() => readSettings());
export function setSetting(patch: Partial<Settings>) {
  useSettings.setState(patch);
  const s = useSettings.getState();
  try {
    localStorage.setItem(
      SETTINGS_KEY,
      JSON.stringify({
        restoreTabs: s.restoreTabs,
        connectRestored: s.connectRestored,
        termTheme: s.termTheme,
        local: s.local,
        programTitles: s.programTitles,
        detectOs: s.detectOs,
        autoReconnect: s.autoReconnect,
        pasteAsk: s.pasteAsk,
        pasteSkip: s.pasteSkip,
        copyOnSelect: s.copyOnSelect,
        rightClickPaste: s.rightClickPaste,
        ligatures: s.ligatures,
        tabMode: s.tabMode,
        barWidth: s.barWidth,
        barCollapsed: s.barCollapsed,
        expandOnHover: s.expandOnHover,
        groupByVault: s.groupByVault,
        vaultColours: s.vaultColours,
        lastVault: s.lastVault,
        finishedNotices: s.finishedNotices,
      }),
    );
  } catch {
    /* not persisted */
  }
}

function toTab(v: unknown): SavedTab | null {
  if (!isRecord(v) || typeof v.pinned !== "boolean") return null;
  if (v.kind === "host" && typeof v.hostId === "string" && v.hostId)
    return { kind: "host", hostId: v.hostId, pinned: v.pinned };
  if (v.kind === "quick" && typeof v.target === "string" && isStorableQuick(v.target))
    return { kind: "quick", target: v.target, pinned: v.pinned };
  if (v.kind === "local") return { kind: "local", pinned: v.pinned };
  if (v.kind === "remote") {
    const { serverId, serverName, dataSource, connectionId, protocol, title } = v;
    const str = (x: unknown): x is string => typeof x === "string" && x.length > 0;
    if (str(serverId) && str(serverName) && str(dataSource) && str(connectionId) && str(protocol) && str(title))
      return { kind: "remote", serverId, serverName, dataSource, connectionId, protocol, title, pinned: v.pinned };
  }
  return null;
}

/** The saved list; anything malformed is dropped entry by entry, and an unreadable store reads as empty. */
export function readTabs(): SavedTabs {
  try {
    const p = readJson(TABS_KEY);
    if (!isRecord(p) || !Array.isArray(p.tabs)) return EMPTY;
    const all = p.tabs.map(toTab);
    const tabs = all.filter((t): t is SavedTab => t !== null);
    const at = typeof p.active === "number" && all[p.active] ? all[p.active] : null;
    return { tabs, active: at ? tabs.indexOf(at) : null };
  } catch {
    return EMPTY;
  }
}

/** The strip's tab order: pinned first, then the rest, each in opening order. */
export const tabOrder = (sessions: Readonly<Record<string, Pick<Session, "tab" | "pinned">>>) => {
  const ids = tabIds(sessions);
  return [...ids.filter((id) => isTabPinned(sessions, id)), ...ids.filter((id) => !isTabPinned(sessions, id))];
};

function snapshot(): SavedTabs {
  const { sessions } = useSessions.getState();
  const all = useSettings.getState().restoreTabs;
  // Ruling 12: each pane is saved as its own tab (layouts are not restored); only a tab's first pane keeps pinned.
  const kept = tabOrder(sessions).flatMap((tab) => {
    const tree = treeFor(tab);
    return (tree ? leaves(tree) : []).flatMap((id, i) => {
      const s = sessions[id];
      const pinned = i === 0 && !!s?.pinned;
      if (!s || (!all && !pinned)) return [];
      const { hostId, quick } = s.target;
      const rd = s.target.remote;
      const t: SavedTab | null = rd
        ? {
            kind: "remote",
            serverId: rd.serverId,
            serverName: rd.serverName,
            dataSource: rd.dataSource,
            connectionId: rd.connectionId,
            protocol: rd.protocol,
            title: s.title,
            pinned,
          }
        : s.target.local
          ? { kind: "local", pinned }
          : hostId
            ? { kind: "host", hostId, pinned }
            : quick && isStorableQuick(quick)
              ? { kind: "quick", target: quick, pinned }
              : null;
      return t ? [{ id, t }] : [];
    });
  });
  const active = focusedOf(useUi.getState().active);
  const i = kept.findIndex((k) => k.id === active);
  return { tabs: kept.map((k) => k.t), active: i < 0 ? null : i };
}

// Saving is live from restore (after unlock) until lock, so a lock's emptied session list never overwrites the save.
let live = false;
let timer: ReturnType<typeof setTimeout> | undefined;
/** Writes the current tabs now (no-op while locked or before restore). */
export function flushTabs() {
  clearTimeout(timer);
  timer = undefined;
  if (!live) return;
  try {
    localStorage.setItem(TABS_KEY, JSON.stringify(snapshot()));
  } catch {
    /* not persisted */
  }
}
const schedule = () => {
  if (!live) return;
  clearTimeout(timer);
  timer = setTimeout(flushTabs, 300);
};
useSessions.subscribe(schedule);
usePanes.subscribe((s, prev) => (s.trees !== prev.trees || s.focused !== prev.focused) && schedule());
useSettings.subscribe(schedule);
useUi.subscribe((s, prev) => s.active !== prev.active && schedule());
if (typeof window !== "undefined") window.addEventListener("beforeunload", flushTabs);

/** Before a lock clears the sessions: save them, then stop saving until the next restore. */
export function suspendTabs() {
  flushTabs();
  clearTimeout(dwell);
  live = false;
}

/**
 * Once per unlock, after the host list has loaded: reopens the saved tabs as idle sessions (deleted hosts dropped;
 * with restore off, only pinned ones), selects the saved active tab, and connects per the setting.
 */
export function restoreTabs() {
  if (live) return;
  live = true;
  // The last vault in view comes back; one that is gone (or a list that failed to load) leaves Personal.
  const { lastVault } = useSettings.getState();
  const { vaults } = useHosts.getState();
  if (lastVault && vaults.some((v) => v.id === lastVault && v.role !== "owner"))
    useHosts.setState({ navVault: lastVault });
  // A hot update re-evaluates this module and resets `live` while the sessions survive; never append to a non-empty list.
  if (Object.keys(useSessions.getState().sessions).length) return schedule();
  const { restoreTabs: all, connectRestored } = useSettings.getState();
  const hosts = new Map(useHosts.getState().hosts.map((h) => [h.id, h]));
  const saved = readTabs();
  const keep = saved.tabs.flatMap((t, i): { i: number; r: Restored }[] => {
    if (!all && !t.pinned) return [];
    if (t.kind === "local")
      return [
        {
          i,
          r: {
            target: { hostId: null, quick: null, local: true },
            title: LOCAL_TITLE,
            pinned: t.pinned,
          },
        },
      ];
    if (t.kind === "remote") {
      const { kind: _, title, pinned, ...remote } = t;
      return [{ i, r: { target: { hostId: null, quick: null, remote }, title, pinned } }];
    }
    if (t.kind === "quick")
      return [
        {
          i,
          r: {
            target: { hostId: null, quick: t.target },
            title: t.target,
            pinned: t.pinned,
          },
        },
      ];
    const h = hosts.get(t.hostId);
    return h
      ? [
          {
            i,
            r: {
              target: { hostId: h.id, quick: null },
              title: h.label,
              pinned: t.pinned,
            },
          },
        ]
      : [];
  });
  const ids = useSessions.getState().restore(keep.map((k) => k.r));
  const active = ids[keep.findIndex((k) => k.i === saved.active)];
  if (active) setActive(active);
  if (ids.length)
    notify.post({
      kind: "notice",
      title: `Restored ${ids.length} tab${ids.length === 1 ? "" : "s"}${connectRestored === "eager" ? "" : " · they connect when you open them"}`,
      source: "Hopkeel",
      link: { settings: ["general"] },
      place: "Settings › General › Restore tabs",
      actions: [],
    });
  const { reconnect } = useSessions.getState();
  for (const id of connectRestored === "eager" ? ids : active ? [active] : []) reconnect(id);
  schedule();
}

/** A restored tab (a single pane) that connects when opened; its session id is the tab's focused pane. */
const lazyIdle = (tab: string) => {
  const id = focusedOf(tab);
  const idle = id && useSessions.getState().sessions[id]?.state === "idle";
  return idle && useSettings.getState().connectRestored === "lazy" ? id : null;
};
let dwell: ReturnType<typeof setTimeout> | undefined;
/** How long arrow-key selection must rest on an idle tab before it connects (passing over one does not). */
export const DWELL_MS = 400;

/**
 * Keyboard selection (arrows, Home/End). In "when I open the tab" mode an idle tab connects only once selection rests
 * on it for DWELL_MS, so arrowing across restored tabs does not connect each one.
 */
export function selectTab(id: string) {
  clearTimeout(dwell);
  setActive(id);
  if (!lazyIdle(id)) return;
  dwell = setTimeout(() => {
    const s = useUi.getState().active === id && lazyIdle(id);
    if (s) useSessions.getState().reconnect(s);
  }, DWELL_MS);
}

/** Pointer click or Enter/Space on a tab: shows it and, in "when I open the tab" mode, connects an idle one at once. */
export function activateTab(id: string) {
  clearTimeout(dwell);
  setActive(id);
  const s = lazyIdle(id);
  if (s) useSessions.getState().reconnect(s);
}
