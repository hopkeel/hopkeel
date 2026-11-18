import { useCallback, useEffect, useState } from "react";
import { commands, type AppStatus } from "../bindings";
import { HostsTab } from "../features/hosts/HostsTab";
import { PromptHost } from "../features/prompts/PromptHost";
import { TerminalView } from "../features/terminal/TerminalView";
import { RecoveryKeyScreen } from "../features/unlock/RecoveryKeyScreen";
import { SetupScreen } from "../features/unlock/SetupScreen";
import { UnlockScreen } from "../features/unlock/UnlockScreen";
import { useSessions } from "../state/sessions";
import { HOSTS, Tabs, isHostsShortcut } from "./Tabs";
import "./app.css";
import "../features/unlock/unlock.css";

/** Unlocked main layout: tab strip plus every tab's view. Session views stay mounted (unmounting closes the SSH session). */
export function Shell({ onOpenPalette }: { onOpenPalette?: () => void }) {
  const ids = Object.keys(useSessions((s) => s.sessions));
  const [active, setActive] = useState(HOSTS);
  const current = active === HOSTS || ids.includes(active) ? active : HOSTS;

  // Newly opened sessions take focus.
  const [seen, setSeen] = useState<string[]>(ids);
  useEffect(() => {
    const added = ids.filter((i) => !seen.includes(i));
    if (added.length) setActive(added[added.length - 1]);
    if (added.length || seen.length !== ids.length) setSeen(ids);
  }, [ids.join()]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (isHostsShortcut(e)) { e.preventDefault(); setActive(HOSTS); }
    };
    // Capture phase so a focused terminal cannot swallow it.
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  return (
    <div className="shell">
      <Tabs active={current} onSelect={setActive} onOpenPalette={onOpenPalette} />
      <div className="panels">
        <div role="tabpanel" id="panel-hosts" aria-labelledby="tab-hosts" className="panel" hidden={current !== HOSTS}><HostsTab /></div>
        {ids.map((id) => (
          <div key={id} role="tabpanel" id={`panel-${id}`} aria-labelledby={`tab-${id}`} className="panel" hidden={current !== id}>
            <TerminalView sessionId={id} />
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
  const refresh = useCallback(() => { setFailed(false); commands.appStatus().then(setStatus, () => setFailed(true)); }, []);
  useEffect(refresh, [refresh]);

  let body = null;
  if (failed) body = (
    <main className="gate"><section className="card" role="alert">
      <h1>Could not start Hopline</h1>
      <p>The app could not read its state. Try again.</p>
      <button className="btn btn-primary" onClick={refresh}>Retry</button>
    </section></main>
  );
  else if (recovery !== null) body = <RecoveryKeyScreen recoveryKey={recovery} onDone={() => { setRecovery(null); setStatus("Unlocked"); }} />;
  else if (status === "Setup") body = <SetupScreen onDone={setRecovery} />;
  else if (status === "Locked") body = <UnlockScreen onUnlocked={() => setStatus("Unlocked")} />;
  else if (status === "Unlocked") body = <Shell />;
  return <>{body}<PromptHost /></>;
}
