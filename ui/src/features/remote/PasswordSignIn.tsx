import { useState } from "react";
import type { GuacField } from "../../bindings";
import { errText } from "../../state/hosts";
import { CodeBoxes, CODE_LEN } from "../unlock/CodeBoxes";
import { BlockedHint, Flyover } from "../hosts/common";
import { answerSignIn, useRemote } from "./store";

const LABEL: Record<"Username" | "Password", string> = { Username: "Username", Password: "Password" };
const ENROL =
  "This server wants you to set up a one-time code first. Sign in to it once in a browser to set it up, then sign in here.";

/**
 * Signing in to a password server (M3b G4): Username and Password, then the one-time code if the server asks. The
 * answers live only in this form's state, go straight to Rust each round, and go when it closes; a refusal clears the
 * secret ones. Nothing is saved.
 */
export function PasswordSignIn({
  serverId,
  fields: first,
  onClose,
}: Readonly<{ serverId: string; fields: readonly GuacField[]; onClose: () => void }>) {
  const name = useRemote((s) => s.servers.find((x) => x.id === serverId)?.name ?? "Remote desktop");
  const [fields, setFields] = useState(first);
  const [values, setValues] = useState<Readonly<Record<string, string>>>({});
  const [busy, setBusy] = useState(false);
  const [fail, setFail] = useState<string | null>(null);
  const set = (k: string, v: string) => setValues((x) => ({ ...x, [k]: v }));
  const missing = fields.find((f) => {
    const v = values[f.name] ?? "";
    return f.kind.kind === "Code" ? v.length < CODE_LEN : f.kind.kind !== "Enrol" && !v;
  });
  const gap = missing
    ? `Enter your ${missing.kind.kind === "Code" ? "one-time code" : missing.kind.kind.toLowerCase()}`
    : null;
  const secret = (f: GuacField) => f.kind.kind !== "Username";

  async function submit() {
    if (gap || busy) return;
    setBusy(true);
    setFail(null);
    try {
      const r = await answerSignIn(
        serverId,
        Object.entries(values).map(([k, value]) => ({ name: k, value })),
      );
      if (r.kind === "SignedIn") return onClose();
      setBusy(false);
      if (r.fields.some((f) => f.kind.kind === "Enrol")) return setFail(ENROL);
      setFields(r.fields);
    } catch (e) {
      setBusy(false);
      setFail(errText(e));
      // A refusal clears the secret answers of the step it refused: the password on the first step, the code on the
      // code step. Answers from an earlier step (the username and password, while the code is asked) stay in this
      // form's state only, for the retry; nothing is stored.
      setValues((x) =>
        Object.fromEntries(Object.entries(x).filter(([k]) => !fields.some((f) => f.name === k && secret(f)))),
      );
    }
  }

  const code = fields.find((f) => f.kind.kind === "Code");
  return (
    <Flyover
      title="Sign in"
      subtitle={name}
      onClose={onClose}
      footer={
        <>
          <BlockedHint reason={gap} />
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            form="guac-signin"
            className="btn btn-primary"
            disabled={busy || !!gap}
            title={gap ?? undefined}
          >
            Sign in
          </button>
        </>
      }
    >
      <form
        id="guac-signin"
        className="editor"
        autoComplete="off"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        {fail && (
          <div role="alert" className="banner v-fail">
            <span>{fail}</span>
          </div>
        )}
        {code ? (
          <>
            <p>Enter the code from your authenticator app.</p>
            <CodeBoxes
              label="One-time code"
              value={values[code.name] ?? ""}
              onChange={(v) => set(code.name, v)}
              disabled={busy}
              autoFocus
            />
          </>
        ) : (
          fields.map((f) =>
            f.kind.kind === "Username" || f.kind.kind === "Password" ? (
              <label key={f.name}>
                {LABEL[f.kind.kind]}
                <input
                  type={f.kind.kind === "Password" ? "password" : "text"}
                  value={values[f.name] ?? ""}
                  spellCheck={false}
                  autoCapitalize="off"
                  autoComplete="off"
                  autoFocus={f === fields[0]}
                  disabled={busy}
                  onChange={(e) => set(f.name, e.target.value)}
                />
              </label>
            ) : null,
          )
        )}
        <p className="hint dim small">
          {code ? "The code" : "Your password"} goes to {name} only and is never saved.
        </p>
        {busy && (
          <p role="status" className="dim small">
            Signing in…
          </p>
        )}
      </form>
    </Flyover>
  );
}
