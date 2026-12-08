import { useEffect, useState, type ReactNode } from "react";
import { commands } from "../../bindings";
import { isAppError } from "../../app/guards";
import { errText, useHosts } from "../../state/hosts";
import { toast, toastFailed } from "../../app/toast";
import { BlockedHint, Flyover } from "../hosts/common";
import { SignIn, effectiveChoice, isHttps, signInGap, toAuth, type SignInValue } from "../vaults/SignIn";
import "../vaults/vaults.css";
import { Callout } from "../../app/Callout";

/** Refusals whose backend text says it all (no URL advice). */
const OWN_TEXT = new Set(["NeedsReEnrolment", "NeedsReview", "Offline", "RemoteAhead", "PushFailed"]);

const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

/** A section card with a chip beside its title (the board's "Remote · SSH"). */
function Card({ title, chip, children }: Readonly<{ title: string; chip?: string; children: ReactNode }>) {
  return (
    <section className="sec-card" aria-label={title}>
      <div className="sec-head">
        <h3>{title}</h3>
        {chip && <span className="v-chip">{chip}</span>}
      </div>
      <div className="sec-body">{children}</div>
    </section>
  );
}

/** "Add a remote" for the personal vault (M3PersonalRemote2 A, D): pushes the vault once to an empty repository, then
 * it syncs like any vault. A refusal keeps the fields so the URL can be corrected. */
export function AddRemote({ onClose }: Readonly<{ onClose: () => void }>) {
  const personal = useHosts((s) => s.vaults.find((v) => v.role === "owner")?.id);
  const refresh = useHosts((s) => s.refresh);
  const [url, setUrl] = useState("");
  const [signin, setSignin] = useState<SignInValue>({
    choice: "agent",
    identity: "",
    token: "",
  });
  const [counts, setCounts] = useState<{
    hosts: number;
    secrets: number;
  } | null>(null);
  const [busy, setBusy] = useState(false);
  const [fail, setFail] = useState<{ msg: string; kind: string } | null>(null);

  useEffect(() => {
    if (!personal) return;
    let live = true;
    commands
      .vaultOverview(personal)
      .then((o) => live && setCounts({ hosts: o.hosts, secrets: o.secrets }))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [personal]);

  // Trying again cannot help until another device approves this one.
  const stuck = fail?.kind === "NeedsReEnrolment";
  const gap = (!url.trim() ? "Enter the repository address" : null) ?? signInGap(url, signin);

  async function submit() {
    if (gap || busy) return;
    setBusy(true);
    setFail(null);
    const { auth, token } = toAuth(url, signin);
    try {
      await commands.setPersonalRemote({
        url: url.trim(),
        auth,
        ca_pem: null,
        token,
      });
    } catch (e) {
      setFail({ msg: toastFailed("Couldn't save the repository", e), kind: isAppError(e) ? e.kind : "" });
      setBusy(false);
      return;
    }
    toast("Saved the repository");
    // Saved: a reload that fails says so inline, never as "Couldn't save".
    await refresh().then(onClose, (e: unknown) => {
      setFail({ msg: errText(e), kind: "" });
      setBusy(false);
    });
  }

  return (
    <Flyover
      title="Back up to a repository"
      subtitle="Personal vault"
      onClose={onClose}
      footer={
        <>
          <BlockedHint reason={gap} />
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            form="add-remote"
            className="btn btn-primary"
            disabled={busy || !!gap || stuck}
            title={gap ?? undefined}
          >
            {fail && !stuck ? "Try again" : "Connect and send"}
          </button>
        </>
      }
    >
      <form
        id="add-remote"
        className="editor"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        {fail && (
          <Callout as="div" tone="warn" className="v-fail" role="alert">
            {fail.kind === "NotEmpty" ? (
              <span>
                <b>Couldn't connect the repository: it isn't empty.</b> Use an empty one for your personal vault.
              </span>
            ) : OWN_TEXT.has(fail.kind) ? (
              <span>
                <b>Couldn't connect the repository.</b> {fail.msg}
              </span>
            ) : (
              <span>
                <b>Couldn't connect the repository: {fail.msg}.</b> Check the repository address, your sign-in, and that
                you have read and write access, then try again.
              </span>
            )}
          </Callout>
        )}
        <p>
          Send your personal vault to a private, empty repository so your other devices can sync it. Only your devices
          and your recovery key can decrypt its secrets.
        </p>
        <Card title="Repository" chip={url.trim() ? (isHttps(url) ? "HTTPS" : "SSH") : undefined}>
          <label>
            Repository address
            <input
              className="mono"
              value={url}
              spellCheck={false}
              aria-describedby="add-remote-help"
              onChange={(e) => setUrl(e.target.value)}
            />
          </label>
          <span className="hint dim small" id="add-remote-help">
            ssh or https. The address must be empty.
          </span>
        </Card>
        <Card title="Sign in to the repository">
          <SignIn url={url} value={{ ...signin, choice: effectiveChoice(url, signin.choice) }} onChange={setSignin} />
        </Card>
        <Card title="First send">
          <p className="dim">
            {counts
              ? `${plural(counts.hosts, "host")} and ${plural(counts.secrets, "sealed secret")}.`
              : "Your hosts and sealed secrets."}{" "}
            This device signs every change from now on.
          </p>
        </Card>
        <Callout as="div" icon="lock">
          Host names, addresses and folders are stored as plain text so changes can be reviewed; secrets are encrypted.
          Keep the address private.
        </Callout>
        {busy && (
          <p role="status" className="dim small">
            Sending your vault…
          </p>
        )}
      </form>
    </Flyover>
  );
}
