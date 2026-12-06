import { Dialog } from "@base-ui/react/dialog";
import type { ReactNode } from "react";
import { BlockedHint } from "../hosts/common";
import { DIALOG_MODAL } from "../prompts/dialog";
import { Beta } from "./Beta";
import "../prompts/prompts.css";
import "./signin.css";

/**
 * The card of adding a server and signing in to one (board GuacSignIn, M3b G8): a step label, the title, the form,
 * then Cancel or Back and the primary action. Closing is ignored while `busy`; the form's values go when it unmounts.
 */
export function SignInCard({
  step,
  title,
  form,
  busy,
  onClose,
  secondary,
  primary,
  blocked,
  children,
}: Readonly<{
  /** "Step 1", "Step 2 of 2"; none when there is only the one step to tell. */
  step?: string;
  title: string;
  /** The form's id, which the primary button submits. */
  form: string;
  busy: boolean;
  onClose: () => void;
  /** The left footer button: Cancel by default. */
  secondary?: { label: string; onClick: () => void };
  primary: string;
  /** Why the primary action can't run yet, or null. */
  blocked: string | null;
  children: ReactNode;
}>) {
  const close = () => !busy && onClose();
  const second = secondary ?? { label: "Cancel", onClick: close };
  return (
    <Dialog.Root open modal={DIALOG_MODAL} disablePointerDismissal onOpenChange={(o) => !o && close()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="dlg-overlay" />
        <Dialog.Popup className="dlg si-dlg">
          <div className="si-step">
            <span>{step}</span>
            <Beta />
          </div>
          <Dialog.Title>{title}</Dialog.Title>
          {children}
          <div className="dlg-actions">
            <BlockedHint reason={blocked} />
            <button type="button" className="btn" onClick={second.onClick} disabled={busy}>
              {second.label}
            </button>
            <button
              type="submit"
              form={form}
              className="btn btn-primary"
              disabled={busy || !!blocked}
              title={blocked ?? undefined}
            >
              {primary}
            </button>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
