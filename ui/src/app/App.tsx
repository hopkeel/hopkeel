import { useCallback, useEffect, useState } from "react";
import { commands, type AppStatus } from "../bindings";
import { HostsTab } from "../features/hosts/HostsTab";
import { PromptHost } from "../features/prompts/PromptHost";
import { TerminalView } from "../features/terminal/TerminalView";
import { RecoveryKeyScreen } from "../features/unlock/RecoveryKeyScreen";
import { SetupScreen } from "../features/unlock/SetupScreen";
import { UnlockScreen } from "../features/unlock/UnlockScreen";
import { useSessions } from "../state/sessions";
import { HOSTS, Tabs } from "./Tabs";
import "./app.css";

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
      if ((e.metaKey || e.ctrlKey) && e.key === "1") { e.preventDefault(); setActive(HOSTS); }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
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
  const refresh = useCallback(() => { commands.appStatus().then(setStatus, () => setStatus("Locked")); }, []);
  useEffect(refresh, [refresh]);

  let body = null;
  if (recovery !== null) body = <RecoveryKeyScreen recoveryKey={recovery} onDone={() => { setRecovery(null); setStatus("Unlocked"); }} />;
  else if (status === "Setup") body = <SetupScreen onDone={setRecovery} />;
  else if (status === "Locked") body = <UnlockScreen onUnlocked={() => setStatus("Unlocked")} />;
  else if (status === "Unlocked") body = <Shell />;
  return <>{body}<PromptHost /></>;
}
