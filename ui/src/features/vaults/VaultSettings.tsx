import { useCallback, useEffect, useId, useRef, useState, type ReactNode } from "react";
import { commands, type AuthDto, type VaultSettingsDto, type VaultSummaryDto } from "../../bindings";
import { copyText } from "../../app/clipboard";
import { IconButton } from "../../app/icons";
import { errText, useHosts } from "../../state/hosts";
import { toast, toastFailed } from "../../app/toast";
import { SaveButton, useSave } from "../../app/useSave";
import { useUi } from "../../state/ui";
import { Confirm, Modal } from "../hosts/common";
import { SignIn, signInGap, toAuth, type SignInChoice, type SignInValue } from "./SignIn";
import { forgetReview } from "./sync";
import { serverName } from "./serverName";
import { VaultRules } from "./VaultRules";
import { Callout } from "../../app/Callout";

function Card({
  title,
  id,
  danger,
  children,
}: Readonly<{ title: string; id: string; danger?: boolean; children: ReactNode }>) {
  return (
    <section className={danger ? "vs-card danger" : "vs-card"} aria-labelledby={id}>
      <div className="v-ch">
        <h3 id={id} className="v-h3">
          {title}
        </h3>
      </div>
      {children}
    </section>
  );
}

function Row({ k, children }: Readonly<{ k?: string; children: ReactNode }>) {
  return (
    <div className="vs-r">
      {k && <span className="k">{k}</span>}
      {children}
    </div>
  );
}

/** "Signs in as" when the server didn't name the account (R02): an SSH sign-in, or a server that didn't say. */
const decides = (a: AuthDto) =>
  `The server decides which account ${
    a.type === "Token"
      ? "the token belongs to"
      : a.type === "CredentialHelper"
        ? "git's credential helper signs in as"
        : "the SSH key belongs to"
  }.`;

/** Vault settings (admin and member variants): the remote, certificate authority, pause, name and the danger zone. */
export function VaultSettings({ vault }: Readonly<{ vault: VaultSummaryDto }>) {
  const [s, setS] = useState<VaultSettingsDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [dlg, setDlg] = useState<"signin" | "remove" | null>(null);
  const [unsynced, setUnsynced] = useState(0);
  const [caName, setCaName] = useState<string | null>(null);
  const save = useSave();
  const file = useRef<HTMLInputElement>(null);
  const refresh = useHosts((st) => st.refresh);
  const identities = useHosts((st) => st.identities);
  const nameWhy = useId();
  const id = vault.id;

  const load = useCallback(
    () =>
      commands.vaultSettings(id).then(
        (v) => {
          setS(v);
          setName(v.name);
        },
        (e: unknown) => setErr(errText(e)),
      ),
    [id],
  );
  useEffect(() => void load(), [load]);

  if (!s)
    return err ? (
      <p role="alert" className="err v-pad">
        {err}
      </p>
    ) : (
      <p className="dim v-pad">Loading…</p>
    );

  /** Saves the whole settings form with `patch` applied; the token only travels when signing in with a new one. */
  async function put(
    patch: Partial<{ name: string; auth: AuthDto; token: string | null; ca_pem: string | null; paused: boolean }>,
    [ok, fail] = s ? [`Saved ${s.name}`, `Couldn't save ${s.name}`] : ["", ""],
  ) {
    if (!s) return false;
    setErr(null);
    try {
      await commands.putVaultSettings(id, {
        name: s.name,
        auth: s.auth,
        token: null,
        ca_pem: s.ca_pem,
        paused: s.paused,
        ...patch,
      });
    } catch (e) {
      setErr(toastFailed(fail, e));
      return false;
    }
    toast(ok);
    // The save landed: a reload that fails says so inline, never as "Couldn't save".
    await Promise.all([load(), refresh()]).catch((e: unknown) => setErr(errText(e)));
    return true;
  }

  const signinText = (a: AuthDto) =>
    a.type === "Agent"
      ? "SSH agent"
      : a.type === "Identity"
        ? `Identity from the Keychain · ${identities.find((i) => i.id === a.value)?.label ?? "unknown identity"}`
        : a.type === "Token"
          ? "Sealed token"
          : "Git credential helper";

  async function askRemove() {
    setErr(null);
    try {
      // Asked now, so the count is the one the confirm names.
      setUnsynced((await commands.vaultOverview(id)).unsynced);
      setDlg("remove");
    } catch (e) {
      setErr(errText(e));
    }
  }

  return (
    <div className="vs-wrap">
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <VaultRules vault={vault} settings={s} onChanged={load} />
      <Card title="Repository" id="h-remote">
        <Row k="Repository address">
          <span>
            <span className="v-fp mono">{s.url}</span>
            <span className="dim small v-sub">To use another address, remove this vault and add it again.</span>
          </span>
        </Row>
        <Row k="Signs in as">
          {s.account && s.auth.type === "Token" ? (
            <span>
              <b>{s.account}</b>
              <span className="dim small v-sub">The account the repository sees for every change from this vault.</span>
            </span>
          ) : s.account && s.auth.type === "CredentialHelper" ? (
            // Board UsabilitySignIn: the helper's account can change, so it is only what it was last time.
            <span>
              Whatever account git on this computer is signed in as
              <span className="dim"> (last time: {s.account})</span>
              <span className="dim small v-sub">Your other computers may be signed in as someone else.</span>
            </span>
          ) : (
            <span className="dim">{decides(s.auth)}</span>
          )}
        </Row>
        <Row k="Sign in">
          <span>{signinText(s.auth)}</span>
          <button type="button" className="btn btn-sm" onClick={() => setDlg("signin")}>
            Change sign-in…
          </button>
        </Row>
        {s.auth.type === "CredentialHelper" && (
          <Row>
            <span className="dim small" role="note">
              Background sync can't use your git credential helper. Add a token here.
            </span>
            <button type="button" className="btn btn-sm" onClick={() => setDlg("signin")}>
              Add a token…
            </button>
          </Row>
        )}
      </Card>
      <Card title="Custom certificate authority" id="h-ca">
        <Row k="Certificate file">
          {s.ca_pem ? (
            <>
              <span className="mono">{caName ?? "Custom certificate"}</span>
              <button type="button" className="btn btn-sm" onClick={() => void put({ ca_pem: null })}>
                Remove
              </button>
            </>
          ) : (
            <>
              <span className="dim">None. The system's trusted authorities are used.</span>
              <button type="button" className="btn btn-sm" onClick={() => file.current?.click()}>
                Choose file…
              </button>
            </>
          )}
          <input
            ref={file}
            type="file"
            accept=".pem,.crt,.cer"
            hidden
            aria-label="Certificate file"
            onChange={(e) => {
              const f = e.target.files?.[0];
              e.target.value = "";
              if (!f) return;
              f.text().then(
                (pem) => put({ ca_pem: pem }).then((ok) => ok && setCaName(f.name)),
                (x: unknown) => setErr(errText(x)),
              );
            }}
          />
        </Row>
      </Card>
      <Card title="Sync" id="h-sync">
        <Row>
          <span>
            <span>Pause sync</span>
            <span className="dim small v-sub">Paused vaults keep your edits on this computer until you resume.</span>
          </span>
          <span className="v-switch">
            <span>{s.paused ? "Paused" : "Off"}</span>
            <button
              type="button"
              className="set-switch"
              role="switch"
              aria-checked={s.paused}
              aria-label="Pause sync"
              onClick={() => void put({ paused: !s.paused })}
            />
          </span>
        </Row>
        <Row>
          <span className="dim small">
            Sync interval and sync on focus apply to every vault. Change them in{" "}
            <button type="button" className="link-btn" onClick={() => useUi.getState().openTool("tool:settings")}>
              Settings › Vaults
            </button>
            .
          </span>
        </Row>
      </Card>
      <Card title="This vault" id="h-this">
        <Row k="Name">
          <span>
            <input
              aria-label="Vault name"
              value={name}
              disabled={!s.can_rename}
              aria-describedby={s.can_rename ? undefined : nameWhy}
              onChange={(e) => setName(e.target.value)}
            />
            {!s.can_rename && (
              <span className="dim small v-sub" id={nameWhy}>
                Only admins can rename the vault.
              </span>
            )}
          </span>
          {s.can_rename && (
            <SaveButton
              saving={save.saving}
              type="button"
              className="btn btn-sm"
              disabled={!name.trim() || name.trim() === s.name}
              onClick={() =>
                void save.run(() =>
                  put({ name: name.trim() }, [`Renamed ${s.name} to ${name.trim()}`, `Couldn't rename ${s.name}`]),
                )
              }
            />
          )}
        </Row>
        <Row k="Vault id">
          <span className="v-fp mono">{s.id}</span>
          <IconButton icon="copy" label="Copy vault id" onClick={() => void copyText(s.id).catch(() => {})} />
        </Row>
        <Row k="Format">
          <span>{s.format}</span>
        </Row>
      </Card>
      <Card title="Danger zone" id="h-danger" danger>
        <Row>
          <span>
            <span>Remove from this computer</span>
            <span className="dim small v-sub">
              Deletes this computer's copy of the vault. Nothing on {serverName(s.url)} is touched.
            </span>
          </span>
          <button type="button" className="btn btn-sm btn-danger" onClick={() => void askRemove()}>
            Remove from this computer…
          </button>
        </Row>
      </Card>
      {dlg === "signin" && (
        <ChangeSignIn
          url={s.url}
          onClose={() => setDlg(null)}
          onSave={async (auth, token) => {
            const ok = await put({ auth, token });
            if (ok) setDlg(null);
            return ok ? null : "Couldn't save the sign-in";
          }}
        />
      )}
      {dlg === "remove" && (
        <Confirm
          title={`Remove ${s.name} from this computer?`}
          body={
            <>
              <p>
                Hopkeel deletes this computer's copy of the vault, its review and conflict files. The team's copy on{" "}
                {serverName(s.url)} and everyone else's copies are not touched.
              </p>
              {unsynced > 0 && (
                <Callout tone="warn" role="note">
                  {unsynced} {unsynced === 1 ? "change" : "changes"} on this computer {unsynced === 1 ? "was" : "were"}{" "}
                  never synced and will be lost.
                </Callout>
              )}
            </>
          }
          action="Remove from this computer"
          typed={s.name}
          onClose={() => setDlg(null)}
          onConfirm={async () => {
            try {
              await commands.removeVault(id);
              forgetReview(id);
            } catch (e) {
              return toastFailed(`Couldn't remove ${s.name}`, e);
            }
            toast(`Removed ${s.name}`);
            await refresh();
            useUi.getState().closeTab("tool:vault");
            return null;
          }}
        />
      )}
    </div>
  );
}

/** "Replace the token…" after a revoke (board UsabilityTokenFollows 3): this vault's Change sign-in, opened on a new
 * token. Saving it ends the footer note on every device of the person. */
export function ReplaceToken({
  vaultId,
  onSaved,
  onClose,
}: Readonly<{ vaultId: string; onSaved?: () => void; onClose: () => void }>) {
  const [s, setS] = useState<VaultSettingsDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const refresh = useHosts((st) => st.refresh);
  useEffect(() => {
    let live = true;
    commands.vaultSettings(vaultId).then(
      (v) => live && setS(v),
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
  }, [vaultId]);
  if (err)
    return (
      <Modal title="Change sign-in" onClose={onClose}>
        <p role="alert" className="err">
          {err}
        </p>
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Close
          </button>
        </div>
      </Modal>
    );
  if (!s) return null;
  return (
    <ChangeSignIn
      url={s.url}
      initial="token"
      onClose={onClose}
      onSave={async (auth, token) => {
        try {
          await commands.putVaultSettings(vaultId, { name: s.name, auth, token, ca_pem: s.ca_pem, paused: s.paused });
        } catch (e) {
          return errText(e);
        }
        await refresh();
        onSaved?.();
        onClose();
        return null;
      }}
    />
  );
}

/** Change how this computer signs in to the remote; a new token replaces the sealed one. */
function ChangeSignIn({
  url,
  initial = "agent",
  onClose,
  onSave,
}: Readonly<{
  url: string;
  initial?: SignInChoice;
  onClose: () => void;
  onSave: (auth: AuthDto, token: string | null) => Promise<string | null>;
}>) {
  const [v, setV] = useState<SignInValue>({ choice: initial, identity: "", token: "" });
  const [err, setErr] = useState<string | null>(null);
  const { saving, run } = useSave();
  const gap = signInGap(url, v);
  return (
    <Modal title="Change sign-in" onClose={onClose}>
      <form
        className="editor"
        onSubmit={async (e) => {
          e.preventDefault();
          if (gap) return;
          const { auth, token } = toAuth(url, v);
          await run(async () => setErr(await onSave(auth, token)));
        }}
      >
        <SignIn url={url} value={v} onChange={setV} />
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <SaveButton saving={saving} disabled={!!gap} title={gap ?? undefined} />
        </div>
      </form>
    </Modal>
  );
}
