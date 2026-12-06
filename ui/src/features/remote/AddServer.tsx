import { useState } from "react";
import type { GuacField } from "../../bindings";
import { Icon } from "../../app/icons";
import { errText } from "../../state/hosts";
import { showServerInHosts } from "../hosts/reveal";
import { PasswordSignIn } from "./PasswordSignIn";
import { SignInCard } from "./SignInCard";
import { addServer, answerSignIn, methodWords, removeServer, signIn, useRemote, type Method } from "./store";
import { hostOf } from "./words";

type Next =
  | { kind: "address" }
  | { kind: "password"; id: string; fields: readonly GuacField[] }
  | { kind: "sso"; id: string; words: string };

/** "Signs in with Microsoft" as the button's verb: "Sign in with Microsoft". */
const verb = (words: string) => words.replace(/^Signs in/, "Sign in");

/** The checked address, read-only, with the line that says the first request to it passed certificate checks. */
function Verified({ url }: Readonly<{ url: string }>) {
  return (
    <>
      <label>
        Server address
        <input className="mono" value={url} readOnly />
      </label>
      <p className="si-ok">
        <Icon name="shieldOk" />
        Certificate verified for {hostOf(url)}
      </p>
    </>
  );
}

/**
 * Add a Guacamole server (M3b G4; board GuacSignIn in G8): its address, then, once the server has said how it signs
 * in, its sign-in in the same card: a password server's fields (then its one-time code as step 2), or single sign-on
 * in its window. The server is named after its host. A refused or unreachable address keeps the field so it can be
 * corrected (an unreachable one is taken out of the list again); a server added but not signed in to stays listed,
 * signed out.
 */
export function AddServer({ onClose }: Readonly<{ onClose: () => void }>) {
  const [url, setUrl] = useState("");
  const [busy, setBusy] = useState(false);
  const [fail, setFail] = useState<string | null>(null);
  const [next, setNext] = useState<Next>({ kind: "address" });
  const gap = !url.trim() ? "Enter the server's address" : null;

  /** Where a server that answered `m` goes next; null when it let us in already. */
  async function after(id: string, m: Exclude<Method, { kind: "Unknown" }>): Promise<Next | null> {
    // Single sign-on opens its window only when asked to: the card says where first.
    if (m.kind === "SingleSignOn") return { kind: "sso", id, words: methodWords(m) ?? "Signs in in its own window" };
    // An empty round: the fields a password server asks for, or straight in (anonymous access).
    const r = await answerSignIn(id, []);
    return r.kind === "SignedIn" ? null : { kind: "password", id, fields: r.fields };
  }

  async function submit() {
    if (gap || busy) return;
    setBusy(true);
    setFail(null);
    const added = await addServer(hostOf(url), url);
    if ("error" in added) {
      setBusy(false);
      return setFail(added.error);
    }
    const id = added.ok.id;
    const m = useRemote.getState().methods[id];
    if (m?.kind === "Unknown" || !m) {
      // Not reachable as typed: taken out again, so a corrected address adds one server, not two.
      await removeServer(id);
      setBusy(false);
      return setFail(`Couldn't reach ${hostOf(url)}. ${m?.kind === "Unknown" ? m.error : "The server didn't answer."}`);
    }
    try {
      const n = await after(id, m);
      if (!n) return onClose();
      setBusy(false);
      setNext(n);
    } catch (e) {
      setBusy(false);
      setFail(errText(e));
    }
  }

  if (next.kind === "password")
    return <PasswordSignIn serverId={next.id} fields={next.fields} onClose={onClose} add={<Verified url={url} />} />;
  const sso = next.kind === "sso" ? next : null;
  return (
    <SignInCard
      step="Step 1"
      title="Add a Guacamole server"
      form="guac-add"
      busy={busy}
      onClose={onClose}
      primary={sso ? verb(sso.words) : "Continue"}
      blocked={gap}
    >
      <form
        id="guac-add"
        className="si-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (!sso) return void submit();
          // Single sign-on finishes in its own window; the server's folder, selected, says so meanwhile.
          void signIn(sso.id);
          showServerInHosts(sso.id);
          onClose();
        }}
      >
        {fail && (
          <p role="alert" className="si-fail">
            {fail}
          </p>
        )}
        {sso ? (
          <>
            <Verified url={url} />
            <p>
              {hostOf(url)} {sso.words.charAt(0).toLowerCase() + sso.words.slice(1)}. You sign in in the window that
              opens; Hopkeel never sees your password.
            </p>
          </>
        ) : (
          <>
            <label>
              Server address
              <input
                className="mono"
                value={url}
                spellCheck={false}
                inputMode="url"
                autoFocus
                placeholder="https://desktops.example.com/guacamole/"
                aria-describedby="guac-add-help"
                disabled={busy}
                onChange={(e) => setUrl(e.target.value)}
              />
            </label>
            <p className="si-note" id="guac-add-help">
              The address you open the server at in a browser. It must start with https.
            </p>
          </>
        )}
        {busy && (
          <p role="status" className="si-note">
            Checking the server…
          </p>
        )}
      </form>
    </SignInCard>
  );
}
