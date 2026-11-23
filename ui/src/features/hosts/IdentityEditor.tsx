import { useEffect, useId, useMemo, useState } from "react";
import { commands, type AuthType, type KeyType, type TotpTarget } from "../../bindings";
import { TotpField } from "../totp/TotpField";
import {
  errText,
  mutate,
  personalVaultId,
  useBlockFor,
  useCreateTarget,
  useHosts,
  useSameVault,
  useSecretBlock,
} from "../../state/hosts";
import { useFirstSecret, type FirstSecretAnswer } from "../vaults/FirstSecret";
import { markEditorGone, reloadFailed, reloadLanded, useUi } from "../../state/ui";
import { BlockedHint, SavedIn, Flyover, isKeyType, pickFile, same, useEditorDirty } from "./common";

const METHODS: [AuthType, string, string][] = [
  ["key", "SSH key", "Recommended"],
  ["password", "Password", "Sealed in the vault"],
  ["agent", "SSH agent", "Keys stay in your agent"],
  ["keyboard_interactive", "Ask each time", "Prompts when you connect"],
  ["none", "None (username only)", "For servers that need no authentication"],
];
type KeyMode = "generate" | "saved" | "import";

/**
 * After a key rotation ends: an open identity editor whose stored key is no longer the one it loaded would write the
 * retired key back on Save, so it reloads, or with unsaved changes is gone (the editor-changed rule). A rotation that
 * switched nothing leaves it alone.
 */
export async function recheckEditorKey() {
  const { editor, editorKey } = useUi.getState();
  if (editor?.kind !== "identity" || !editor.id || editorKey === null) return;
  const now = await commands.getIdentity(editor.id).then(
    (v) => v.key_id,
    () => editorKey,
  );
  // Another editor (or a reload) since: the answer is not this editor's.
  if (useUi.getState().editor !== editor || useUi.getState().editorKey !== editorKey) return;
  if (now !== editorKey) markEditorGone("This identity's key was rotated", editor);
}

/**
 * Create or edit an identity. Secrets only flow out to the backend: an existing password is shown
 * as a flag (`has_password`), never a value, and typed secrets are cleared after save.
 */
export function IdentityEditor({
  target,
  onClose,
  onSaved,
}: {
  /** A new object (same id) loads the identity again: a clean editor whose key was rotated under it. */
  target: { readonly id: string | null };
  /** Cancel, ×, Esc: the host asks first when there are unsaved changes. */
  onClose: () => void;
  onSaved: () => void;
}) {
  const identityId = target.id;
  const formId = useId();
  const identities = useHosts((s) => s.identities);
  // Taken when the editor opened: a vault switch meanwhile never moves the save (owner R1 review F1).
  const cv = useCreateTarget();
  const totpTarget = useMemo<TotpTarget | null>(
    () => (identityId ? { type: "Identity", value: identityId } : null),
    [identityId],
  );
  const [label, setLabel] = useState("");
  const [username, setUsername] = useState("");
  const [auth, setAuth] = useState<AuthType>("key");
  const [keyMode, setKeyMode] = useState<KeyMode>("generate");
  const [keyId, setKeyId] = useState<string | null>(null);
  const [keyType, setKeyType] = useState<KeyType>("ed25519");
  const [pem, setPem] = useState("");
  const [path, setPath] = useState<string | null>(null);
  const [hasPassword, setHasPassword] = useState(false);
  // Secrets: component state only, cleared after every save.
  const [password, setPassword] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [err, setErr] = useState<string | null>(null);
  // The key as loaded: sent with Save so the backend refuses a stale editor's write over a rotation (A-I3).
  const [loadedKey, setLoadedKey] = useState<string | null>(null);
  useEffect(() => {
    useUi.setState({ editorKey: loadedKey });
    return () => useUi.setState({ editorKey: null });
  }, [loadedKey]);
  // The flyover remounts this per identity, so the initial state is the reset state. Unsaved: any typed secret,
  // or a field that differs from what was loaded (a new identity: from the defaults).
  const fields = { label, username, auth, keyMode, keyId, keyType };
  const [initial, setInitial] = useState<unknown>(identityId ? null : fields);
  const dirty = !!(password || passphrase || pem || path) || (initial !== null && !same(fields, initial));
  useEditorDirty(dirty ? label.trim() || "the new identity" : null);
  useEffect(() => {
    if (!target.id) return;
    let live = true;
    commands.getIdentity(target.id).then(
      (v) => {
        if (!live || !reloadLanded()) return;
        setLabel(v.label);
        setUsername(v.username);
        setAuth(v.auth_type);
        setKeyId(v.key_id);
        setLoadedKey(v.key_id);
        setHasPassword(v.has_password);
        setKeyMode(v.key_id ? "saved" : "generate");
        setInitial({
          label: v.label,
          username: v.username,
          auth: v.auth_type,
          keyMode: v.key_id ? "saved" : "generate",
          keyId: v.key_id,
          keyType: "ed25519",
        });
      },
      (e) => {
        if (!live) return;
        reloadFailed();
        setErr(errText(e));
      },
    );
    return () => {
      live = false;
    };
  }, [target]);

  // A new identity, or a key made here, goes in the vault the user is in; unknown: Save waits.
  // Its own vault (a saved identity's, else where a new one goes): a key from another vault would not load.
  const ownVault = identityId ? identities.find((x) => x.id === identityId)?.vault_id : cv.id;
  const sameVault = useSameVault(ownVault);
  const keys = useHosts((s) => s.keys).filter(sameVault);
  const creating = !identityId || (auth === "key" && keyMode !== "saved");
  // A key made here goes in the identity's own vault (a new identity's: the captured target; R1-4).
  const keyVault = identityId ? (ownVault ?? null) : cv.id;
  const keyBlock = useBlockFor(keyVault);
  // The admin-only rule: a member makes no key and sets no password here (a saved key can still be chosen).
  const secretWhy = useSecretBlock(keyVault);
  const whyId = useId();
  const held = secretWhy ? whyId : undefined;
  const needsSecret = auth === "key" ? keyMode !== "saved" : auth === "password" && !hasPassword;
  const block = (creating ? keyBlock : null) ?? (needsSecret ? secretWhy : null);

  const first = useFirstSecret();

  async function save() {
    if (block) return;
    setErr(null);
    let key_id = keyId;
    // A key or password goes into the vault: the first one in a team vault asks who can open it (owner R2 D2). A new
    // identity may go to Personal instead, with its key; a saved one stays where it is.
    let into = keyVault;
    if (keyVault && ((auth === "key" && keyMode !== "saved") || (auth === "password" && password))) {
      let answer: FirstSecretAnswer;
      try {
        answer = await first.ask({
          vaultId: keyVault,
          name: label.trim() || "this identity",
          personal: !identityId,
          used: !!identityId,
        });
      } catch (x) {
        return setErr(errText(x));
      }
      if (answer === "cancel") return;
      if (answer === "personal") into = personalVaultId();
    }
    const e = await mutate(async () => {
      if (auth === "key" && keyMode !== "saved") {
        if (!into) throw new Error("Choose a vault");
        const k =
          keyMode === "generate"
            ? await commands.generateKey(label, keyType, passphrase || null, into)
            : await commands.importKey(label, pem.trim() || null, pem.trim() ? null : path, passphrase || null, into);
        key_id = k.id;
        // Keep the new key even if saving the identity fails, so a retry does not make another.
        setKeyId(k.id);
        setKeyMode("saved");
      }
      await commands.saveIdentity(
        {
          id: identityId,
          vault_id: into,
          label,
          username,
          auth_type: auth,
          password: auth === "password" ? password || null : null,
          key_id: auth === "key" ? key_id : null,
        },
        loadedKey,
      );
    });
    setPassword("");
    setPassphrase("");
    setPem("");
    if (e) return setErr(e);
    if (keyVault) first.confirmed(keyVault);
    onSaved();
  }

  const pwLabel = hasPassword ? "New password (leave blank to keep the saved one)" : "Password";
  return (
    <Flyover
      title={identityId ? (initial === null ? "Loading…" : `Edit ${label || "identity"}`) : "New identity"}
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <BlockedHint reason={block} />
          <button type="submit" form={formId} className="btn btn-primary" disabled={!!block} title={block ?? undefined}>
            Save
          </button>
        </>
      }
    >
      <form
        id={formId}
        className="editor"
        aria-label={identityId ? `Edit identity ${label}` : "New identity"}
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        <SavedIn id={identityId ? (ownVault ?? null) : cv.id} />
        {first.dialog}
        <p className="dim">
          An identity is a username plus how to prove it. Give it to a folder once and every host inside uses it.
        </p>
        <label>
          Name
          <input required value={label} onChange={(e) => setLabel(e.target.value)} />
        </label>
        <label>
          Username
          <input required value={username} autoComplete="off" onChange={(e) => setUsername(e.target.value)} />
        </label>
        <fieldset className="methods">
          <legend>Sign in with</legend>
          {METHODS.map(([v, name, hint]) => (
            <label key={v} className="method" data-on={auth === v}>
              <input
                type="radio"
                name="auth"
                value={v}
                checked={auth === v}
                // A saved password the rule keeps: no switch to a method that would drop it.
                disabled={!!held && hasPassword && v !== "password"}
                aria-describedby={held && hasPassword && v !== "password" ? held : undefined}
                onChange={() => setAuth(v)}
              />
              <span>{name}</span>
              <span className="dim">{hint}</span>
            </label>
          ))}
        </fieldset>

        {auth === "key" && (
          <fieldset className="sub">
            <legend>Key</legend>
            <div role="radiogroup" aria-label="Key source" className="seg">
              {(
                [
                  ["generate", "Generate new"],
                  ["saved", "Use a saved key"],
                  ["import", "Import file or paste"],
                ] as const
              ).map(([m, t]) => (
                <label key={m} data-on={keyMode === m}>
                  <input
                    type="radio"
                    name="keymode"
                    checked={keyMode === m}
                    disabled={!!held && m !== "saved"}
                    aria-describedby={m !== "saved" ? held : undefined}
                    onChange={() => setKeyMode(m)}
                  />
                  {t}
                </label>
              ))}
            </div>
            {keyMode === "generate" && (
              <label>
                Key type
                <select value={keyType} onChange={(e) => isKeyType(e.target.value) && setKeyType(e.target.value)}>
                  <option value="ed25519">Ed25519 (recommended)</option>
                  <option value="rsa4096">RSA 4096</option>
                  <option value="ecdsa256">ECDSA P-256</option>
                </select>
              </label>
            )}
            {keyMode === "saved" && (
              <label>
                Saved key
                <select required value={keyId ?? ""} onChange={(e) => setKeyId(e.target.value || null)}>
                  <option value="">Choose a key…</option>
                  {keys.map((k) => (
                    <option key={k.id} value={k.id}>
                      {k.label} · {k.key_type}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {keyMode === "import" && (
              <>
                <label>
                  Paste a private key
                  <textarea
                    rows={3}
                    className="mono"
                    value={pem}
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => setPem(e.target.value)}
                  />
                </label>
                <div className="row">
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={async () => setPath(await pickFile("Import private key").catch(() => null))}
                  >
                    Choose file…
                  </button>
                  <span className="mono dim">{path ?? "No file chosen"}</span>
                </div>
              </>
            )}
            {keyMode !== "saved" && (
              <label>
                Passphrase (optional)
                <input
                  type="password"
                  autoComplete="new-password"
                  value={passphrase}
                  onChange={(e) => setPassphrase(e.target.value)}
                />
              </label>
            )}
          </fieldset>
        )}
        {auth === "password" && (
          <>
            {hasPassword && <p className="dim">Password saved. It is never shown.</p>}
            <label>
              {pwLabel}
              <input
                type="password"
                autoComplete="new-password"
                value={password}
                required={!hasPassword}
                disabled={!!held}
                aria-describedby={held}
                onChange={(e) => setPassword(e.target.value)}
              />
            </label>
          </>
        )}
        {(auth === "key" || auth === "password") && <BlockedHint id={whyId} reason={secretWhy} />}
        <TotpField target={totpTarget} />
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
      </form>
    </Flyover>
  );
}
