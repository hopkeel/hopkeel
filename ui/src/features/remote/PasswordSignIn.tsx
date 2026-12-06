import { useState, type ReactNode } from "react";
import type { GuacField } from "../../bindings";
import { errText } from "../../state/hosts";
import { CodeBoxes, CODE_LEN } from "../unlock/CodeBoxes";
import { SignInCard } from "./SignInCard";
import { answerSignIn, useRemote } from "./store";
import { hostOf } from "./words";

const LABEL: Record<"Username" | "Password", string> = { Username: "Username", Password: "Password" };
const ENROL =
  "This server wants you to set up a one-time code first. Sign in to it once in a browser to set it up, then sign in here.";

/**
 * Signing in to a password server (M3b G4; board GuacSignIn in G8): Username and Password, then the one-time code if
 * the server asks, as step 2 with Back. The answers live only in this form's state, go straight to Rust each round,
 * and go when it closes; a refusal clears the secret ones. Nothing is saved (R1).
 * `add`: the first step of adding the server (its address, already checked, above the fields).
 */
export function PasswordSignIn({
  serverId,
  fields: first,
  onClose,
  add,
}: Readonly<{ serverId: string; fields: readonly GuacField[]; onClose: () => void; add?: ReactNode }>) {
  const server = useRemote((s) => s.servers.find((x) => x.id === serverId));
  const name = server?.name ?? "Remote desktop";
  const host = server ? hostOf(server.url) : name;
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
  const code = fields.find((f) => f.kind.kind === "Code");
  const user = first.find((f) => f.kind.kind === "Username");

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
  // Back from the code: the first step again, its answers kept, the code dropped.
  const back = () => {
    setFail(null);
    setValues((x) => Object.fromEntries(Object.entries(x).filter(([k]) => k !== code?.name)));
    setFields(first);
  };

  return (
    <SignInCard
      step={code ? "Step 2 of 2" : add ? "Step 1" : undefined}
      title={code ? "Enter your one-time code" : add ? "Add a Guacamole server" : `Sign in to ${name}`}
      form="guac-signin"
      busy={busy}
      onClose={onClose}
      secondary={code ? { label: "Back", onClick: back } : undefined}
      primary={code ? "Sign in" : "Continue"}
      blocked={gap}
    >
      <form
        id="guac-signin"
        className="si-form"
        autoComplete="off"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        {fail && (
          <p role="alert" className="si-fail">
            {fail}
          </p>
        )}
        {code ? (
          <>
            <p>
              {host} asks for the 6-digit code from your authenticator app
              {user && values[user.name] ? (
                <>
                  {" "}
                  for <strong>{values[user.name]}</strong>
                </>
              ) : null}
              .
            </p>
            <CodeBoxes
              label="One-time code"
              value={values[code.name] ?? ""}
              onChange={(v) => set(code.name, v)}
              disabled={busy}
              autoFocus
            />
          </>
        ) : (
          <>
            {add}
            {fields.map((f) =>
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
            )}
          </>
        )}
        <p className="si-note">
          {code
            ? "The sign-in token stays in Hopkeel's memory and ends when you lock, quit or sign out."
            : `Your password goes to ${name} only and is never saved. Works with the server's own users and LDAP.`}
        </p>
        {busy && (
          <p role="status" className="si-note">
            Signing in…
          </p>
        )}
      </form>
    </SignInCard>
  );
}
