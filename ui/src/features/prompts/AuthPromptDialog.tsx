import { Dialog } from "@base-ui/react/dialog";
import { useEffect, useRef, useState } from "react";
import type { KiPrompt, PromptKind } from "../../bindings";
import { CodeRing } from "../totp/CodeRing";
import { DIALOG_MODAL } from "./dialog";
import "../totp/totp.css";
import "./prompts.css";

type Auth = Extract<PromptKind, { type: "KeyboardInteractive" | "Passphrase" }>;

/** A code filled from the vault is sent after this many seconds unless the user edits it. */
export const SEND_IN = 2;

const PASSPHRASE: readonly KiPrompt[] = [
  { text: "Key passphrase", echo: false, vault_code: null, rejected_note: null },
];

/**
 * onSubmit gets answers (KI) or one passphrase; null cancels. Values live only in local state and are cleared on send.
 * `waited`: the prompt queued behind another, so a filled code may be stale: it is never sent by itself, and
 * `onRefresh` fetches the current one.
 */
export function AuthPromptDialog({
  kind,
  onSubmit,
  waited = false,
  onRefresh,
}: {
  kind: Auth;
  onSubmit: (answers: string[] | null) => void;
  waited?: boolean;
  onRefresh?: () => Promise<string>;
}) {
  const prompts = kind.type === "Passphrase" ? PASSPHRASE : kind.prompts;
  const [vals, setVals] = useState<string[]>(() => prompts.map((p) => p.vault_code ?? ""));
  const filled = prompts.findIndex((p) => p.vault_code !== null);
  // Sent by itself only when the code is the whole answer; with other prompts it is filled and waits.
  const [counting, setCounting] = useState(filled >= 0 && prompts.length === 1 && !waited);
  const [refreshErr, setRefreshErr] = useState<string | null>(null);
  const refresh = async () => {
    if (!onRefresh) return;
    try {
      const code = await onRefresh();
      setVals((v) => v.map((x, j) => (j === filled ? code : x)));
      setRefreshErr(null);
    } catch {
      setRefreshErr("Could not get the current code. Type it from your authenticator app.");
    }
  };
  const [left, setLeft] = useState(SEND_IN);
  const [announce, setAnnounce] = useState("");
  const inputs = useRef<(HTMLInputElement | null)[]>([]);
  const send = (a: string[] | null) => {
    setCounting(false);
    setVals(prompts.map(() => ""));
    onSubmit(a);
  };
  // The timer below sends whatever the latest render would send.
  const sendLatest = useRef(() => {});
  useEffect(() => {
    sendLatest.current = () => send(vals);
  });
  useEffect(() => {
    if (filled < 0) return;
    // Filled in just after mount, so the live region announces it (text present at mount is often not read).
    const say = setTimeout(() => setAnnounce("Code filled from vault"), 100);
    if (!counting) return () => clearTimeout(say);
    const tick = setInterval(() => setLeft((l) => Math.max(1, l - 1)), 1000);
    const go = setTimeout(() => sendLatest.current(), SEND_IN * 1000);
    return () => {
      clearTimeout(say);
      clearInterval(tick);
      clearTimeout(go);
    };
  }, [counting, filled]);
  const edit = () => {
    setCounting(false);
    const el = inputs.current[filled];
    el?.focus();
    el?.select();
  };

  return (
    <Dialog.Root open modal={DIALOG_MODAL} disablePointerDismissal onOpenChange={(o) => !o && send(null)}>
      <Dialog.Portal>
        <Dialog.Backdrop className="dlg-overlay" />
        <Dialog.Popup className="dlg" aria-label="Authentication required">
          <Dialog.Title>
            {kind.type === "Passphrase" ? `Passphrase for ${kind.hop}` : kind.name || `Sign in to ${kind.hop}`}
          </Dialog.Title>
          <Dialog.Description>
            {kind.type === "KeyboardInteractive" && kind.instructions ? kind.instructions : kind.hop}
          </Dialog.Description>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              send(vals);
            }}
            style={{ display: "contents" }}
          >
            {prompts.map((p, i) => (
              // Prompts are a fixed list for the dialog's lifetime: the index is their identity.
              <label key={i}>
                {p.text}
                <input
                  ref={(el) => {
                    inputs.current[i] = el;
                  }}
                  type={p.echo || i === filled ? "text" : "password"}
                  className={i === filled ? "totp-filled-input" : undefined}
                  autoFocus={i === 0}
                  autoComplete="off"
                  spellCheck={false}
                  value={vals[i]}
                  onChange={(e) => {
                    setCounting(false);
                    setVals(vals.map((v, j) => (j === i ? e.target.value : v)));
                  }}
                />
                {p.rejected_note && (
                  <span role="alert" className="err">
                    {p.rejected_note}
                  </span>
                )}
              </label>
            ))}
            {counting ? (
              <span className="totp-filled">
                <CodeRing period={SEND_IN} remaining={SEND_IN} />
                Filled from the vault · sends in {left} s
              </span>
            ) : waited && filled >= 0 ? (
              <span className="totp-filled">
                Filled from the vault · it may have expired while this waited
                {onRefresh && (
                  <button type="button" className="btn btn-sm" onClick={() => void refresh()}>
                    Refresh code
                  </button>
                )}
              </span>
            ) : (
              filled >= 0 && <span className="totp-filled">Filled from the vault</span>
            )}
            {refreshErr && (
              <span role="alert" className="err">
                {refreshErr}
              </span>
            )}
            <span role="status" className="sr">
              {announce}
            </span>
            <div className="dlg-actions">
              {counting ? (
                <>
                  <button type="button" className="btn" onClick={edit}>
                    Edit code
                  </button>
                  <button type="submit" className="btn btn-primary">
                    Send now
                  </button>
                </>
              ) : (
                <>
                  <button type="button" className="btn" onClick={() => send(null)}>
                    Cancel
                  </button>
                  <button type="submit" className="btn btn-primary">
                    Continue
                  </button>
                </>
              )}
            </div>
          </form>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
