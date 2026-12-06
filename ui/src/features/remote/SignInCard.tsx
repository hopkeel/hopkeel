import { Dialog } from "@base-ui/react/dialog";
import { useEffect, useRef, type ReactNode } from "react";
import { BlockedHint } from "../hosts/common";
import { DIALOG_MODAL } from "../prompts/dialog";
import { useUi } from "../../state/ui";
import { Beta } from "./Beta";
import "../prompts/prompts.css";
import "./signin.css";

/** False once the card is cancelled or gone: a late answer is dropped, not shown (R-06). Cancel sets it first. */
export function useLive() {
  const liveRef = useRef(false);
  useEffect(() => {
    liveRef.current = true;
    return () => {
      liveRef.current = false;
    };
  }, []);
  return liveRef;
}

/**
 * The popup the sign-in cards sit in. It stays mounted from step to step, so focus goes back to what opened it when it
 * closes. Esc closes it at any time, busy or not: a stalled server never holds the app behind it.
 */
export function SignInDialog({ onClose, children }: Readonly<{ onClose: () => void; children: ReactNode }>) {
  // Back to what opened it (the editor's invoker, taken when it was asked for) once it has really gone: checked a tick
  // later, so a remount (StrictMode) keeps focus where it is.
  const mountedRef = useRef(false);
  useEffect(() => {
    mountedRef.current = true;
    const back = useUi.getState().editorInvoker;
    return () => {
      mountedRef.current = false;
      queueMicrotask(() => {
        if (!mountedRef.current && back?.isConnected && !back.closest("[hidden]")) back.focus();
      });
    };
  }, []);
  return (
    <Dialog.Root open modal={DIALOG_MODAL} disablePointerDismissal onOpenChange={(o) => !o && onClose()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="dlg-overlay" />
        <Dialog.Popup className="dlg si-dlg">{children}</Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/**
 * One step of adding a server and signing in to one (board GuacSignIn, M3b G8), inside a {@link SignInDialog}: a step
 * label, the title, the form, then Cancel or Back and the primary action. Cancel works while `busy` (the late answer
 * is dropped); Back waits. The form's values go when it unmounts.
 */
export function SignInCard({
  step,
  title,
  form,
  busy,
  onClose,
  secondary,
  primary,
  focusPrimary,
  blocked,
  children,
}: Readonly<{
  /** "Step 1 of 2", "Step 2 of 2"; none when there is only the one step to tell. */
  step?: string;
  title: string;
  /** The form's id, which the primary button submits. */
  form: string;
  busy: boolean;
  onClose: () => void;
  /** The left footer button, in place of Cancel. */
  secondary?: { label: string; onClick: () => void };
  primary: string;
  /** The primary button takes focus: a step with no field to type in. */
  focusPrimary?: boolean;
  /** Why the primary action can't run yet, or null. */
  blocked: string | null;
  children: ReactNode;
}>) {
  return (
    <>
      <div className="si-step">
        <span>{step}</span>
        <Beta />
      </div>
      <Dialog.Title>{title}</Dialog.Title>
      {children}
      <div className="dlg-actions">
        <BlockedHint reason={blocked} />
        {secondary ? (
          <button type="button" className="btn" onClick={secondary.onClick} disabled={busy}>
            {secondary.label}
          </button>
        ) : (
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
        )}
        <button
          type="submit"
          form={form}
          className="btn btn-primary"
          disabled={busy || !!blocked}
          title={blocked ?? undefined}
          autoFocus={focusPrimary}
        >
          {primary}
        </button>
      </div>
    </>
  );
}
