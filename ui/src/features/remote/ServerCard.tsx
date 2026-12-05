import { useId, useState } from "react";
import type { GuacServer } from "../../bindings";
import { Confirm } from "../hosts/common";
import { cancelSignIn, methodWords, removeServer, setOptions, signIn, signOut, useRemote } from "./store";

/** Who is signed in to a server, in words. */
export function stateWords(s: GuacServer): string {
  switch (s.state.kind) {
    case "SignedIn":
      return `Signed in as ${s.state.username}`;
    case "SigningIn":
      return "Signing in…";
    case "SignInNeeded":
      return "Sign-in expired";
    case "SignedOut":
      return "Signed out";
  }
}

/** One server on Settings › Remote desktop: its address and sign-in, Sign in or out, its two options, and Remove. */
export function ServerCard({ server: s }: Readonly<{ server: GuacServer }>) {
  const method = useRemote((st) => st.methods[s.id]);
  const signInError = useRemote((st) => st.signInError[s.id] ?? null);
  const [err, setErr] = useState<string | null>(null);
  const [removing, setRemoving] = useState(false);
  const idp = method?.kind === "SingleSignOn" ? method.idp_host : null;
  const pending = s.state.kind === "SigningIn";
  const signedIn = s.state.kind === "SignedIn";
  const nameId = useId();
  const act = async (f: () => Promise<string | null>) => setErr(await f());
  return (
    <div className="rds-server" role="group" aria-labelledby={nameId}>
      <div className="rds-top">
        <div className="rds-id">
          <span className="rds-name" id={nameId}>
            {s.name}
          </span>
          <span className="rds-url mono">{s.url}</span>
          <span className="rds-meta">{stateWords(s)}</span>
          {methodWords(method) && <span className="rds-meta">{methodWords(method)}</span>}
        </div>
        {pending ? null : signedIn ? (
          <button
            type="button"
            className="btn btn-sm"
            aria-label={`Sign out of ${s.name}`}
            onClick={() => void act(() => signOut(s.id))}
          >
            Sign out
          </button>
        ) : (
          <button
            type="button"
            className="btn btn-sm btn-primary"
            aria-label={`Sign in to ${s.name}`}
            onClick={() => void signIn(s.id)}
          >
            Sign in
          </button>
        )}
      </div>
      {pending && (
        <div className="rds-wait">
          <span role="status">{idp ? "Finish signing in in the window that opened" : "Signing in…"}</span>
          <button type="button" className="btn btn-sm" onClick={() => void cancelSignIn(s.id)}>
            Cancel
          </button>
        </div>
      )}
      {(signInError ?? err) && (
        <p role="alert" className="err small">
          {signInError ?? err}
        </p>
      )}
      {/* Not offered where every sign-in has to be private (macOS before 14). */}
      {idp && s.can_stay_signed_in && (
        <Toggle
          label={`Stay signed in to ${idp}`}
          note="Keeps the identity provider's sign-in between app restarts. Off: you sign in to it again each time the app starts."
          on={s.stay_signed_in}
          onFlip={(on) => act(() => setOptions(s.id, { staySignedIn: on }))}
        />
      )}
      <Toggle
        label="Share the clipboard with remote sessions"
        note="Text you copy here can be pasted on the remote desktop, and the other way round. Off: nothing is shared."
        on={s.share_clipboard}
        onFlip={(on) => act(() => setOptions(s.id, { shareClipboard: on }))}
      />
      <div className="rds-foot">
        <button
          type="button"
          className="link-btn danger"
          aria-label={`Remove ${s.name}…`}
          onClick={() => setRemoving(true)}
        >
          Remove…
        </button>
      </div>
      {removing && (
        <Confirm
          title={`Remove ${s.name}?`}
          body="This device signs out of it and forgets it. Its connections leave Hosts; open sessions end."
          action="Remove"
          onConfirm={() => removeServer(s.id)}
          onClose={() => setRemoving(false)}
        />
      )}
    </div>
  );
}

function Toggle({
  label,
  note,
  on,
  onFlip,
}: Readonly<{ label: string; note: string; on: boolean; onFlip: (on: boolean) => Promise<void> }>) {
  const [busy, setBusy] = useState(false);
  const id = useId();
  return (
    <div className="rds-opt">
      <div className="set-text">
        <span className="set-label" id={id}>
          {label}
        </span>
        <span className="set-note">{note}</span>
      </div>
      <button
        type="button"
        className="set-switch"
        role="switch"
        aria-checked={on}
        aria-labelledby={id}
        disabled={busy}
        onClick={() => {
          setBusy(true);
          void onFlip(!on).finally(() => setBusy(false));
        }}
      />
    </div>
  );
}
