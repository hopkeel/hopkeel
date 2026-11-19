import { useCallback, useEffect, useRef, useState } from "react";
import { isAppError } from "../../app/guards";
import { commands, type TwoStepSetup, type TwoStepStatus } from "../../bindings";
import { TurnOffTwoStepDialog } from "./TurnOffTwoStepDialog";
import { TwoStepSetupPanel } from "./TwoStepSetupPanel";

const date = (secs: number) =>
  new Date(secs * 1000).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });

/** Settings › Security › Two-step unlock: the switch row, the setup panel and the turn-off dialog. */
export function TwoStep({ onToast }: { readonly onToast: (text: string) => void }) {
  const [status, setStatus] = useState<TwoStepStatus | null>(null);
  const [setup, setSetup] = useState<TwoStepSetup | null>(null);
  // Whether the backend holds a setup key, for the unmount cleanup below.
  const pending = useRef(false);
  const mounted = useRef(false);
  const show = (s: TwoStepSetup | null) => {
    pending.current = s !== null;
    setSetup(s);
  };
  // Leaving Security (or Settings) with the panel open drops the key in the backend. Here rather than in the panel:
  // a StrictMode remount runs this cleanup before any setup exists, so it never cancels a live one.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (pending.current) void commands.cancelTwoStepSetup().catch(() => {});
    };
  }, []);
  const [turningOff, setTurningOff] = useState(false);
  const [starting, setStarting] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const load = useCallback(() => {
    let live = true;
    void commands.twoStepStatus().then(
      (s) => live && setStatus(s),
      () => {}, // unknown: the switch stays off and the row says nothing more
    );
    return () => {
      live = false;
    };
  }, []);
  useEffect(load, [load]);

  const on = status?.on ?? false;
  // Started from the click, never from a mount effect: each begin makes a new key.
  async function toggle() {
    setErr(null);
    if (on) return setTurningOff(true);
    if (setup) {
      void commands.cancelTwoStepSetup().catch(() => {});
      return show(null);
    }
    if (starting) return;
    setStarting(true);
    try {
      const started = await commands.beginTwoStepSetup();
      // The page went away while the key was being made: drop it now rather than leave it in the backend.
      if (!mounted.current) return void commands.cancelTwoStepSetup().catch(() => {});
      show(started);
    } catch (x) {
      setErr(isAppError(x) ? x.message : "Two-step setup could not start.");
    }
    setStarting(false);
  }

  return (
    <div>
      <h3>Two-step unlock</h3>
      <div className="set-row">
        <div className="set-text">
          <span className="set-label">Ask for a one-time code when unlocking</span>
          <span className="set-note">
            After your passphrase, Hopline asks for the 6-digit code from your authenticator app. Your recovery key
            still works without a code.
          </span>
          {status && !setup && (
            <span className="set-note ts-state">
              {!on ? "Off" : status.set_up_at === null ? "On" : `On · Set up on ${date(status.set_up_at)}`}
            </span>
          )}
          {err && (
            <span role="alert" className="set-err">
              {err}
            </span>
          )}
        </div>
        <button
          className="set-switch"
          role="switch"
          aria-checked={on || setup !== null}
          aria-label="Ask for a one-time code when unlocking"
          disabled={starting}
          onClick={() => void toggle()}
        />
      </div>
      {setup && (
        <TwoStepSetupPanel
          setup={setup}
          onDone={(turnedOn) => {
            show(null);
            if (turnedOn) {
              onToast("Two-step unlock is on");
              load();
            }
          }}
        />
      )}
      {turningOff && (
        <TurnOffTwoStepDialog
          onClose={() => setTurningOff(false)}
          onOff={() => {
            setTurningOff(false);
            setStatus({ on: false, set_up_at: null });
            onToast("Two-step unlock is off");
          }}
        />
      )}
    </div>
  );
}
