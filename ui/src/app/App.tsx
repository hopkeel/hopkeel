import { useCallback, useEffect, useState, type ReactNode } from "react";
import { useShallow } from "zustand/shallow";
import { commands, type AppStatus } from "../bindings";
import { HostsTab } from "../features/hosts/HostsTab";
import { Keychain } from "../features/hosts/Keychain";
import { guardExternalDrops } from "../features/hosts/HostTable";
import { PromptHost } from "../features/prompts/PromptHost";
import { TerminalView } from "../features/terminal/TerminalView";
import { RecoverScreen } from "../features/unlock/RecoverScreen";
import { RecoveryKeyScreen } from "../features/unlock/RecoveryKeyScreen";
import { SetupScreen } from "../features/unlock/SetupScreen";
import { UnlockScreen } from "../features/unlock/UnlockScreen";
import { CommandPalette } from "../features/palette/CommandPalette";
import { useSessions } from "../state/sessions";
import { toggleRail, useUi } from "../state/ui";
import {
  HOSTS,
  TOOLS,
  Tabs,
  isCloseTabShortcut,
  isRailShortcut,
  isHostsShortcut,
  isPaletteShortcut,
  type ToolId,
} from "./Tabs";
import { PanelBoundary } from "./PanelBoundary";
import { BarActions, TitleBar } from "./TitleBar";
import "./app.css";
import "../features/unlock/unlock.css";

/** Unlocked main layout: title bar with the tabs, plus every tab's view. Session views stay mounted (unmounting closes the SSH session). */
export function Shell({ onOpenPalette }: { onOpenPalette?: () => void }) {
  // Ids only: each TerminalView selects its own session (P-02).
  const ids = useSessions(useShallow((s) => Object.keys(s.sessions)));
  const [active, setActive] = useState(HOSTS);
  // Closable tool tabs (M1: only the Keychain); they stay mounted while hidden.
  const [tools, setTools] = useState<ToolId[]>([]);
  const current = active === HOSTS || ids.includes(active) || tools.includes(active as ToolId) ? active : HOSTS;
  const openTool = useCallback((id: string) => {
    if (!(id in TOOLS)) return;
    setTools((t) => (t.includes(id as ToolId) ? t : [...t, id as ToolId]));
    setActive(id);
  }, []);

  // Newly opened sessions take focus. Adjusted during render, so the new tab shows on the first paint.
  const [seen, setSeen] = useState<string[]>(ids);
  const added = ids.filter((i) => !seen.includes(i));
  if (added.length || seen.length !== ids.length) {
    const last = added[added.length - 1];
    if (last !== undefined) setActive(last);
    setSeen(ids);
  }

  // Mirror the active tab for the Close tab command.
  useEffect(() => {
    useUi.setState({ active: current });
  }, [current]);
  // Editors requested from the palette: Hosts owns host/import, the Keychain owns identity.
  // Adjusted during render when the request changes; `null` first so a request made before mount still applies.
  const editor = useUi((s) => s.editor);
  const [seenEditor, setSeenEditor] = useState<typeof editor>(null);
  if (editor !== seenEditor) {
    setSeenEditor(editor);
    if (editor?.kind === "identity") openTool("tool:keychain");
    else if (editor) setActive(HOSTS);
  }

  const close = useSessions((s) => s.close);
  const closeTab = useCallback(
    (id: string) => {
      if (id === HOSTS) return;
      const wasActive = current === id;
      if (wasActive) setActive(HOSTS);
      if (id in TOOLS) setTools((t) => t.filter((x) => x !== id));
      else close(id);
      if (wasActive) setTimeout(() => document.getElementById("tab-hosts")?.focus(), 0);
    },
    [current, close],
  );

  // The palette's Close tab command uses the same path as Ctrl+W.
  useEffect(() => {
    useUi.setState({ closeTab });
  }, [closeTab]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const inTerminal = e.target instanceof Element && !!e.target.closest(".xterm");
      if (isCloseTabShortcut(e, inTerminal)) {
        // Never under another modal; the shortcut is still swallowed so the webview cannot act on it.
        e.preventDefault();
        if (!document.querySelector('[role="dialog"][data-state="open"]')) closeTab(current);
      } else if (isHostsShortcut(e)) {
        e.preventDefault();
        setActive(HOSTS);
      } else if (isRailShortcut(e)) {
        e.preventDefault();
        toggleRail();
      }
    };
    // Capture phase so a focused terminal cannot swallow it.
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [closeTab, current]);

  return (
    <div className="shell">
      <TitleBar right={<BarActions onOpenPalette={onOpenPalette} />}>
        <Tabs active={current} onSelect={setActive} onClose={closeTab} onNew={onOpenPalette} tools={tools} />
      </TitleBar>
      <div className="panels">
        <div role="tabpanel" id="panel-hosts" aria-labelledby="tab-hosts" className="panel" hidden={current !== HOSTS}>
          <PanelBoundary>
            <HostsTab onOpenTool={openTool} />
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
            <PanelBoundary>{id === "tool:keychain" && <Keychain />}</PanelBoundary>
          </div>
        ))}
        {ids.map((id) => (
          <div
            key={id}
            role="tabpanel"
            id={`panel-${id}`}
            aria-labelledby={`tab-${id}`}
            className="panel"
            hidden={current !== id}
          >
            <PanelBoundary>
              <TerminalView sessionId={id} />
            </PanelBoundary>
          </div>
        ))}
      </div>
    </div>
  );
}

export function App() {
  const [status, setStatus] = useState<AppStatus | null>(null);
  // Recovery key lives in component state only, never the store.
  const [recovery, setRecovery] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [recovering, setRecovering] = useState(false);
  const load = useCallback(() => {
    commands.appStatus().then(setStatus, () => setFailed(true));
  }, []);
  const refresh = () => {
    setFailed(false);
    load();
  };
  useEffect(load, [load]);
  useEffect(() => guardExternalDrops(document), []);
  const [palette, setPalette] = useState(false);
  useEffect(() => {
    useUi.setState({
      onLocked: () => {
        setPalette(false);
        setStatus("Locked");
      },
    });
  }, []);
  // The palette only lives while unlocked; reset during render rather than in an effect.
  if (status !== "Unlocked" && palette) setPalette(false);
  useEffect(() => {
    if (status !== "Unlocked") return;
    const onKey = (e: KeyboardEvent) => {
      const inTerminal = e.target instanceof Element && !!e.target.closest(".xterm");
      // Never over another modal (host-key or password prompts, editors holding secrets).
      if (isPaletteShortcut(e, inTerminal) && !document.querySelector('[role="dialog"][data-state="open"]')) {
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
          <h1>Could not start Hopline</h1>
          <p>The app could not read its state. Try again.</p>
          <button className="btn btn-primary" onClick={refresh}>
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
  else if (status === "Setup") body = <SetupScreen onDone={setRecovery} />;
  else if (status === "Locked" && recovering)
    body = (
      <RecoverScreen
        onUnlocked={() => {
          setRecovering(false);
          setStatus("Unlocked");
        }}
        onCancel={() => setRecovering(false)}
      />
    );
  else if (status === "Locked")
    body = <UnlockScreen onUnlocked={() => setStatus("Unlocked")} onRecover={() => setRecovering(true)} />;
  else if (status === "Unlocked") {
    bar = null;
    body = (
      <>
        <Shell onOpenPalette={() => setPalette(true)} />
        {palette && <CommandPalette onClose={() => setPalette(false)} />}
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
