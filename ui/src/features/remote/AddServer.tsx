import { useRef, useState } from "react";
import type { GuacField } from "../../bindings";
import { Icon } from "../../app/icons";
import { errText } from "../../state/hosts";
import { showServerInHosts } from "../hosts/reveal";
import { PasswordSignIn } from "./PasswordSignIn";
import { SignInCard, SignInDialog, useLive } from "./SignInCard";
import {
  addServer,
  answerSignIn,
  methodWords,
  probeMethod,
  removeServer,
  signIn,
  useRemote,
  type Method,
} from "./store";
import { hostOf } from "./words";

type Next =
  | { kind: "address" }
  | { kind: "password"; id: string; fields: readonly GuacField[] }
  | { kind: "sso"; id: string; words: string };

/** The latest attempt at each address, across cards: a cancelled attempt whose add lands late removes its server only
 * if no attempt since (this card again, or a new one opened after the cancel) has asked for the same address (R2-2). */
const claims = new Map<string, number>();
let lastClaim = 0;
const addressKey = (u: string) => u.trim().toLowerCase().replace(/\/+$/, "");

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
 * corrected (an unreachable one is taken out of the list again). A server added whose first sign-in round failed stays
 * listed, and Continue tries it again rather than adding it twice. Cancel or Esc closes the card at any time; a server
 * this attempt added while a request was still out is taken out again when it answers. A server added but not signed
 * in to at the password step stays listed, signed out.
 */
export function AddServer({ onClose }: Readonly<{ onClose: () => void }>) {
  const [url, setUrl] = useState("");
  const [busy, setBusy] = useState(false);
  const [fail, setFail] = useState<string | null>(null);
  const [next, setNext] = useState<Next>({ kind: "address" });
  // The server this card added (or found already listed), kept so a retry at the same address reuses it.
  const added = useRef<{ id: string; url: string; existed: boolean } | null>(null);
  const liveRef = useLive();
  const gap = !url.trim() ? "Enter the server's address" : null;
  const cancel = () => {
    liveRef.current = false;
    onClose();
  };
  /** After a cancel: a server this attempt added goes again, unless a later attempt has claimed its address; one that
   * was listed before stays. */
  const dropAdded = (claim: number) => {
    const a = added.current;
    if (a && !a.existed && claims.get(addressKey(a.url)) === claim) void removeServer(a.id);
  };

  /** Where a server that answered `m` goes next; null when it let us in already. */
  async function after(id: string, m: Exclude<Method, { kind: "Unknown" }>): Promise<Next | null> {
    // Single sign-on opens its window only when asked to: the card says where first.
    if (m.kind === "SingleSignOn")
      return {
        kind: "sso",
        id,
        words: methodWords(m) ?? "Signs in in its own window",
      };
    // An empty round: the fields a password server asks for, or straight in (anonymous access).
    const r = await answerSignIn(id, []);
    return r.kind === "SignedIn" ? null : { kind: "password", id, fields: r.fields };
  }

  /** The server at `u`: the one added before at that address, or a new one. A string is why it couldn't be. */
  async function serverAt(u: string): Promise<{ id: string; existed: boolean } | string> {
    const had = added.current;
    if (had?.url === u) {
      await probeMethod(had.id);
      return had;
    }
    if (had && !had.existed) {
      const err = await removeServer(had.id);
      if (err) return `Couldn't take ${hostOf(had.url)} out of the list: ${err}`;
    }
    added.current = null;
    const r = await addServer(hostOf(u), u);
    if ("error" in r) return r.error;
    added.current = { id: r.ok.id, url: u, existed: r.existed };
    return added.current;
  }

  async function submit() {
    if (gap || busy) return;
    setBusy(true);
    setFail(null);
    const u = url.trim();
    const claim = ++lastClaim;
    claims.set(addressKey(u), claim);
    const s = await serverAt(u);
    if (!liveRef.current) return dropAdded(claim);
    if (typeof s === "string") {
      setBusy(false);
      return setFail(s);
    }
    const m = useRemote.getState().methods[s.id];
    if (m?.kind === "Unknown" || !m) {
      const why = `Couldn't reach ${hostOf(u)}. ${m?.kind === "Unknown" ? m.error : "The server didn't answer."}`;
      // Not reachable as typed: taken out again, so a corrected address adds one server, not two.
      const err = s.existed ? null : await removeServer(s.id);
      if (!err && !s.existed) added.current = null;
      if (!liveRef.current) return;
      setBusy(false);
      return setFail(err ? `${why} It's still in the list: removing it failed. ${err}` : why);
    }
    try {
      const n = await after(s.id, m);
      if (!liveRef.current) return dropAdded(claim);
      if (!n) return onClose();
      setBusy(false);
      setNext(n);
    } catch (e) {
      if (!liveRef.current) return dropAdded(claim);
      // The server stays listed; Continue tries it again.
      setBusy(false);
      setFail(errText(e));
    }
  }

  if (next.kind === "password")
    return (
      <SignInDialog onClose={cancel}>
        <PasswordSignIn serverId={next.id} fields={next.fields} onClose={cancel} add={<Verified url={url} />} />
      </SignInDialog>
    );
  const sso = next.kind === "sso" ? next : null;
  return (
    <SignInDialog onClose={cancel}>
      <SignInCard
        step="Step 1 of 2"
        title="Add a Guacamole server"
        form="guac-add"
        busy={busy}
        onClose={cancel}
        primary={sso ? verb(sso.words) : "Continue"}
        focusPrimary={!!sso}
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
                  readOnly={busy}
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
    </SignInDialog>
  );
}
