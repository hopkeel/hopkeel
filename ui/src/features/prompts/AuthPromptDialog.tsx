import * as Dialog from "@radix-ui/react-dialog";
import { useState } from "react";
import type { PromptKind } from "../../bindings";
import "./prompts.css";

type Auth = Extract<PromptKind, { type: "KeyboardInteractive" | "Passphrase" }>;

/** onSubmit gets answers (KI) or one passphrase; null cancels. Values live only in local state and are cleared on send. */
export function AuthPromptDialog({ kind, onSubmit }: { kind: Auth; onSubmit: (answers: string[] | null) => void }) {
  const prompts = kind.type === "Passphrase" ? [{ text: "Key passphrase", echo: false }] : kind.prompts;
  const [vals, setVals] = useState<string[]>(() => prompts.map(() => ""));
  const send = (a: string[] | null) => {
    setVals(prompts.map(() => ""));
    onSubmit(a);
  };
  return (
    <Dialog.Root open onOpenChange={(o) => !o && send(null)}>
      <Dialog.Portal>
        <Dialog.Overlay className="dlg-overlay" />
        <Dialog.Content
          className="dlg"
          aria-label="Authentication required"
          onInteractOutside={(e) => e.preventDefault()}
        >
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
              <label key={i}>
                {p.text}
                <input
                  type={p.echo ? "text" : "password"}
                  autoFocus={i === 0}
                  autoComplete="off"
                  value={vals[i]}
                  onChange={(e) => setVals(vals.map((v, j) => (j === i ? e.target.value : v)))}
                />
              </label>
            ))}
            <div className="dlg-actions">
              <button type="button" className="btn" onClick={() => send(null)}>
                Cancel
              </button>
              <button type="submit" className="btn btn-primary">
                Continue
              </button>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
