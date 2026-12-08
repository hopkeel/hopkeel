import { useCallback, useEffect, useState, type ReactNode } from "react";
import { useShallow } from "zustand/shallow";
import { commands, type AppStatus } from "../bindings";
import { VaultTab } from "../features/vaults/VaultTab";
import { HostsTab } from "../features/hosts/HostsTab";
import { Keychain } from "../features/hosts/Keychain";
import { EditorFlyover } from "../features/hosts/EditorFlyover";
import { askBeforeClose, CloseConfirm } from "../features/files/CloseConfirm";
import { FillHost } from "../features/snippets/FillDialog";
import { SnippetsTab } from "../features/snippets/SnippetsTab";
import { RunDialogHost } from "../features/snippets/RunDialog";
import { RunTab } from "../features/snippets/RunTab";
import { TunnelHost } from "../features/tunnels/TunnelHost";
import { SyncHost } from "../features/vaults/SyncHost";
import { RemoteHost } from "../features/remote/RemoteHost";
import { TunnelsTab } from "../features/tunnels/TunnelsTab";
import { guardExternalDrops } from "../features/hosts/HostTable";
import { OPEN_DIALOG } from "../features/prompts/dialog";
import { PromptHost } from "../features/prompts/PromptHost";
import { MenuSettings } from "./MenuSettings";
import { BroadcastDialog } from "../features/panes/Broadcast";
import { PasteDialog } from "../features/terminal/PasteDialog";
import { SessionPanels, SplitStatus } from "../features/split/SessionPanels";
import {
  FILES_NOTE,
  RAIL_NOTE,
  announce,
  focusTerminal,
  inView,
  unview,
  useSplit,
  viewShown,
} from "../features/split/split";
import { PickTray } from "../features/split/PickTray";
import { Sketch } from "../features/split/Sketch";
import { RecoverScreen } from "../features/unlock/RecoverScreen";
import { RecoveryKeyScreen } from "../features/unlock/RecoveryKeyScreen";
import { SetupScreen } from "../features/unlock/SetupScreen";
import { CodeScreen } from "../features/unlock/CodeScreen";
import { UnlockScreen } from "../features/unlock/UnlockScreen";
import { loadLocalInfo } from "../features/local/local";
import { CommandPalette } from "../features/palette/CommandPalette";
import { Settings } from "../features/settings/Settings";
import { SyncCenter } from "../features/vaults/center/SyncCenter";
import { useHosts } from "../state/hosts";
import { isTabPinned, tabIds, useSessions } from "../state/sessions";
import { Icon } from "./icons";
// oxlint-disable-next-line import/no-unassigned-import -- registers the auto-reconnect store subscription (tabs.ts cannot import it: cycle)
import "../state/reconnect";
// oxlint-disable-next-line import/no-unassigned-import -- registers the built-in side views (core.files)
import "../features/files/register";
import { activateTab, restoreTabs, selectTab, tabOrder } from "../state/tabs";
import { onOpenEditor, requestEditor, setActive, toggleRail, useUi } from "../state/ui";
import {
  HOSTS,
  KEYCHAIN,
  isFixedTab,
  Tabs,
  isToolId,
  isCloseTabShortcut,
  isRailShortcut,
  isHostsShortcut,
  isNextTabShortcut,
  isPaletteShortcut,
  stripOrder,
  type ToolId,
} from "./Tabs";
import { WorkingOverlay } from "../features/brand/WorkingOverlay";
import { keysCaptured } from "../features/remote/capture";
import { PanelBoundary } from "./PanelBoundary";
import { isBarShortcut, isBrowseFilesShortcut, isNewHostShortcut, isSettingsShortcut } from "./shortcuts";
import { BAR_COLLAPSED, LeftBar } from "./LeftBar";
import { rememberClosed, watchUnseen } from "./sessionMarks";
import { watchTasks } from "../features/session/finished";
import { FinishedToast } from "../features/session/FinishedToast";
import { ToastHost } from "./ToastHost";
import { UpdateCard } from "../features/updates/UpdateCard";
import { WhatsNew } from "../features/updates/WhatsNew";
import { watchUpdates } from "../features/updates/updates";
import { noteFirstStatus, showOnLaunch } from "../features/updates/whatsNewState";
import { watchVaultColours } from "../features/vaults/colours";
import { setSetting, useSettings } from "../state/tabs";
import { runCommand } from "../features/palette/commands";
import { shortcutHeld } from "./keyGuard";
import { BarActions, SearchPill, TitleBar } from "./TitleBar";
import "./app.css";
import "./tabbar.css";
import "../features/unlock/unlock.css";

/** The key went to the editor flyover (its fields, or the region itself). */
/** An open menu; one playing its exit motion has lost `data-open` and no longer holds the keys. */
const inFlyover = (e: KeyboardEvent) => e.target instanceof Element && !!e.target.closest(".flyover");

/** Unlocked main layout: title bar with the tabs, plus every tab's view. Session views stay mounted (unmounting closes the SSH session). */
export function Shell({ onOpenPalette }: { onOpenPalette?: () => void }) {
  // Tab ids only: each pane's TerminalView selects its own session (P-02).
  const ids = useSessions(useShallow((s) => tabIds(s.sessions)));
  // The store holds the active id (set by tab clicks, shortcuts, closing, and sessions.open); a stale id shows Hosts.
  const active = useUi((s) => s.active);
  // Closable tool tabs (Keychain, Settings); they stay mounted while hidden.
  const [tools, setTools] = useState<ToolId[]>([]);
  const current =
    isFixedTab(active) || ids.includes(active) || (isToolId(active) && tools.includes(active)) ? active : HOSTS;
  const openTool = useCallback((id: string) => {
    if (!isToolId(id)) return;
    // Keychain is a fixed tab: always there, only shown.
    if (id !== KEYCHAIN) setTools((t) => (t.includes(id) ? t : [...t, id]));
    setActive(id);
  }, []);
  const mode = useSettings((s) => s.tabMode);
  const barWidth = useSettings((s) => s.barWidth);
  const barCollapsed = useSettings((s) => s.barCollapsed);

  // The palette's New identity opens the Keychain beside its editor; import and export show Hosts, which opens
  // them. Host editors open in the flyover over whatever tab is showing (HostsTab supplies the folder).
  useEffect(
    () =>
      onOpenEditor((kind) => {
        if (kind === "identity") {
          openTool("tool:keychain");
          requestEditor({ kind: "identity", id: null });
        } else if (kind === "import" || kind === "export") setActive(HOSTS);
      }),
    [openTool],
  );

  const close = useSessions((s) => s.closeTab);
  const closeNow = useCallback(
    (id: string) => {
      // A pane of the view on screen: it leaves the view first, which moves focus to a neighbouring pane.
      const before = useUi.getState().active;
      const inShownView = viewShown() && inView(useSplit.getState().tree, id);
      if (inShownView) unview(id);
      const heir = useUi.getState().active;
      // Only when the closed pane had the keys do they move to the pane that took over (never out of the strip).
      if (inShownView && before === id && heir !== id) requestAnimationFrame(() => focusTerminal(heir));
      const wasActive = heir === id;
      if (wasActive) setActive(HOSTS);
      if (isToolId(id)) setTools((t) => t.filter((x) => x !== id));
      else {
        rememberClosed(id);
        close(id);
      }
      if (wasActive) setTimeout(() => document.getElementById("tab-hosts")?.focus(), 0);
    },
    [close],
  );
  const closeTab = useCallback(
    (id: string) => {
      // Hosts, Keychain and pinned tabs never close (×, middle-click, Ctrl+W, the palette and the tab menu all come here).
      if (isFixedTab(id) || isTabPinned(useSessions.getState().sessions, id)) return;
      // Live Files transfers ask first (P24); the confirm closes through closeNow.
      if (!isToolId(id) && askBeforeClose(id)) return;
      closeNow(id);
    },
    [closeNow],
  );

  // The palette's Close tab command uses the same path as Ctrl+W; its Settings command opens the tool tab.
  useEffect(() => {
    useUi.setState({ closeTab, openTool });
    return () => useUi.setState({ closeTab: () => {}, openTool: () => {} });
  }, [closeTab, openTool]);

  // This device's OS and default shell, for its row, tabs and Settings (fetched once per app run).
  useEffect(loadLocalInfo, []);
  // Each vault's colour (handed out on first sight) and the tabs that finished out of sight, while unlocked.
  useEffect(watchVaultColours, []);
  useEffect(watchUnseen, []);
  // Running commands' clock, idle fallback and finished notices (Task 21).
  useEffect(watchTasks, []);
  // What's new, once, on the first unlock after an update.
  useEffect(showOnLaunch, []);
  // The open vault was removed: Personal comes into view, and is remembered (only against a loaded list, never the
  // empty one at unlock).
  useEffect(
    () =>
      useHosts.subscribe((s) => {
        if (s.loaded && s.navVault && s.vaults.length && !s.vaults.some((v) => v.id === s.navVault)) {
          useHosts.setState({ navVault: null });
          setSetting({ lastVault: null });
        }
      }),
    [],
  );

  // Restored tabs come back once the host list has loaded after unlock (restoreTabs runs once per unlock).
  useEffect(() => {
    const run = () => void (useHosts.getState().loaded && restoreTabs());
    run();
    return useHosts.subscribe(run);
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // A remote desktop that captures the keyboard gets every key (Esc Esc releases it).
      if (keysCaptured(e)) return;
      const inTerminal = e.target instanceof Element && !!e.target.closest(".xterm");
      if (isCloseTabShortcut(e, inTerminal)) {
        // Never under another modal, nor typed in the editor flyover (non-modal, so OPEN_DIALOG never matches it);
        // the shortcut is still swallowed so the webview cannot act on it.
        e.preventDefault();
        if (!document.querySelector(OPEN_DIALOG) && !inFlyover(e)) closeTab(current);
      } else if (isNextTabShortcut(e)) {
        // Every tab in strip order, the ones in "+N" too. Not under a modal, in the editor flyover or an open menu:
        // the key is theirs there (left alone, not swallowed).
        if (shortcutHeld(e.target)) return;
        e.preventDefault();
        const all = useSessions.getState().sessions;
        const open = tabOrder(all);
        const order = stripOrder(open, open.filter((id) => isTabPinned(all, id)).length, tools);
        const next = order[(order.indexOf(current) + (e.shiftKey ? -1 : 1) + order.length) % order.length];
        if (next) selectTab(next);
      } else if (isNewHostShortcut(e) || isSettingsShortcut(e) || isBrowseFilesShortcut(e)) {
        // The palette's own commands, so key and palette share one disabled rule (a no-op when greyed there). Never
        // under a modal, an open menu or typed in the editor flyover; swallowed either way so the webview cannot act.
        e.preventDefault();
        if (shortcutHeld(e.target)) return;
        if (isBrowseFilesShortcut(e) && viewShown()) return announce(FILES_NOTE);
        runCommand(isNewHostShortcut(e) ? "host.new" : isSettingsShortcut(e) ? "settings.open" : "files.browse");
      } else if (isHostsShortcut(e)) {
        e.preventDefault();
        setActive(HOSTS);
      } else if (isRailShortcut(e)) {
        e.preventDefault();
        if (viewShown()) announce(RAIL_NOTE);
        else toggleRail();
      } else if (isBarShortcut(e) && useSettings.getState().tabMode === "left") {
        // Only the left bar collapses (on top the key is left to the shell). Never under a modal, an open menu or in
        // the flyover; swallowed either way.
        e.preventDefault();
        if (shortcutHeld(e.target)) return;
        runCommand("tabs.collapse");
      }
    };
    // Capture phase so a focused terminal cannot swallow it.
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [closeTab, current, tools]);

  return (
    <div className="shell" data-tabs={mode}>
      <TitleBar
        lead={mode === "left" ? (barCollapsed ? BAR_COLLAPSED : barWidth) : undefined}
        right={<BarActions onOpenPalette={onOpenPalette} pill={mode === "top"} />}
      >
        {mode === "top" ? (
          <Tabs
            active={current}
            onSelect={selectTab}
            onActivate={activateTab}
            onClose={closeTab}
            onNew={onOpenPalette}
            tools={tools}
          />
        ) : (
          <div className="bar-centre" data-tauri-drag-region>
            <SearchPill onOpenPalette={onOpenPalette} />
          </div>
        )}
      </TitleBar>
      <div className="work">
        {/* Before the panels in one fixed place, so switching modes never remounts a session's view (R-19). */}
        {mode === "left" && (
          <LeftBar active={current} onActivate={activateTab} onClose={closeTab} onNew={onOpenPalette} tools={tools} />
        )}
        <div className="panels">
          {/* First in the panels, so Tab reaches its layouts right after the title bar (top, or the left bar collapsed). */}
          {(mode === "top" || barCollapsed) && <PickTray place="top" />}
          <div
            role="tabpanel"
            id="panel-hosts"
            aria-labelledby="tab-hosts"
            className="panel"
            hidden={current !== HOSTS}
          >
            <PanelBoundary focusId="tab-hosts">
              <HostsTab onOpenTool={openTool} />
            </PanelBoundary>
          </div>
          <div
            role="tabpanel"
            id={`panel-${KEYCHAIN}`}
            aria-labelledby={`tab-${KEYCHAIN}`}
            className="panel"
            hidden={current !== KEYCHAIN}
          >
            <PanelBoundary focusId={`tab-${KEYCHAIN}`}>
              <Keychain />
            </PanelBoundary>
          </div>
          {tools.map((id) => (
            <div
              key={id}
              role="tabpanel"
              id={`panel-${id}`}
              aria-labelledby={`tab-${id}`}
              className="panel"
              hidden={current !== id}
            >
              <PanelBoundary focusId={`tab-${id}`}>
                <ToolView id={id} />
              </PanelBoundary>
            </div>
          ))}
          <SessionPanels ids={ids} current={current} />
          <SplitStatus />
          <Sketch />
        </div>
        <EditorFlyover />
      </div>
      <FillHost />
      <RunDialogHost />
      <TunnelHost />
      <SyncHost />
      <RemoteHost />
      <CloseConfirm onClose={closeNow} />
      <BroadcastDialog />
      <PasteDialog />
      <ToastHost>
        <UpdateCard />
        <FinishedToast />
      </ToastHost>
      <WhatsNew />
    </div>
  );
}

function ToolView({ id }: { id: ToolId }) {
  switch (id) {
    case "tool:keychain":
      return <Keychain />;
    case "tool:snippets":
      return <SnippetsTab />;
    case "tool:tunnels":
      return <TunnelsTab />;
    case "tool:run":
      return <RunTab />;
    case "tool:settings":
      return <Settings />;
    case "tool:vault":
      return <VaultTab />;
    case "tool:sync":
      return <SyncCenter />;
    default: {
      const never: never = id;
      return never;
    }
  }
}

export function App() {
  const [status, setStatus] = useState<AppStatus | null>(null);
  // Recovery key lives in component state only, never the store.
  const [recovery, setRecovery] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [recovering, setRecovering] = useState(false);
  // Shown on the passphrase screen after two-step unlock sent the user back to it.
  const [notice, setNotice] = useState<string | null>(null);
  const load = useCallback(() => {
    commands.appStatus().then(
      (s) => {
        noteFirstStatus(s);
        setStatus(s);
      },
      () => setFailed(true),
    );
  }, []);
  const refresh = () => {
    setFailed(false);
    load();
  };
  useEffect(load, [load]);
  useEffect(() => guardExternalDrops(document), []);
  // The release feed, at launch and once a day; nothing installs without the person's click.
  useEffect(watchUpdates, []);
  const [palette, setPalette] = useState(false);
  useEffect(() => {
    useUi.setState({
      onLocked: () => {
        setPalette(false);
        setNotice(null);
        setStatus("Locked");
      },
    });
  }, []);
  // The palette only lives while unlocked; reset during render rather than in an effect.
  if (status !== "Unlocked" && palette) setPalette(false);
  useEffect(() => {
    if (status !== "Unlocked") return;
    const onKey = (e: KeyboardEvent) => {
      if (keysCaptured(e)) return;
      const inTerminal = e.target instanceof Element && !!e.target.closest(".xterm");
      // Never over another modal (host-key or password prompts), nor from inside the editor flyover (it holds secrets).
      if (isPaletteShortcut(e, inTerminal) && !document.querySelector(OPEN_DIALOG) && !inFlyover(e)) {
        e.preventDefault();
        setPalette(true);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [status]);

  // The window is undecorated: every screen but the Shell (which has its own) gets a bare frame.
  let bar: ReactNode = <TitleBar />;
  let body = null;
  if (failed)
    body = (
      <main className="gate">
        <section className="card" role="alert">
          <h1>Could not start Hopkeel</h1>
          <p>The app could not read its state. Try again.</p>
          <button className="btn btn-primary" onClick={refresh}>
            <Icon name="refresh" />
            Retry
          </button>
        </section>
      </main>
    );
  else if (recovery !== null)
    body = (
      <RecoveryKeyScreen
        recoveryKey={recovery}
        onDone={() => {
          setRecovery(null);
          setStatus("Unlocked");
        }}
      />
    );
  // A paired device never has a recovery key of its own: straight to Unlocked.
  else if (status === "Setup") body = <SetupScreen onDone={setRecovery} onPaired={() => setStatus("Unlocked")} />;
  else if ((status === "Locked" || status === "NeedsCode") && recovering)
    body = (
      <RecoverScreen
        onUnlocked={() => {
          setRecovering(false);
          setNotice(null);
          setStatus("Unlocked");
        }}
        onCancel={() => setRecovering(false)}
      />
    );
  else if (status === "Locked")
    body = (
      <UnlockScreen
        key={notice ?? ""}
        notice={notice}
        onUnlocked={(s) => {
          setNotice(null);
          setStatus(s);
        }}
        onRecover={() => setRecovering(true)}
      />
    );
  // Nothing behind the passphrase (Shell, restored tabs, connects) mounts until the code is accepted.
  else if (status === "NeedsCode")
    body = (
      <CodeScreen
        onUnlocked={() => setStatus("Unlocked")}
        onStartOver={(n) => {
          setNotice(n);
          setStatus("Locked");
        }}
        onRecover={() => setRecovering(true)}
      />
    );
  else if (status === "Unlocked") {
    bar = null;
    body = (
      <>
        <Shell onOpenPalette={() => setPalette(true)} />
        <MenuSettings />
        {/* Mounted closed too, so its close can play (it shrinks back into the pill). */}
        <CommandPalette open={palette} onClose={() => setPalette(false)} />
        <WorkingOverlay />
      </>
    );
  }
  return (
    <>
      {bar}
      {body}
      <PanelBoundary>
        <PromptHost />
      </PanelBoundary>
    </>
  );
}
