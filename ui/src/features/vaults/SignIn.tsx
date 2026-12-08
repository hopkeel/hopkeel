import { useId, useState } from "react";
import type { AuthDto } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { IconButton } from "../../app/icons";
import { Segmented } from "../../app/Segmented";

export type SignInChoice = "agent" | "identity" | "helper" | "token";
export type SignInValue = { choice: SignInChoice; identity: string; token: string };

/** ssh remotes (git@host:…, ssh://…) sign in with the agent or a Keychain identity; https ones with the git credential
 * helper or a sealed token. The URL's scheme picks which pair is offered. */
export const isHttps = (url: string) => /^https?:\/\//i.test(url.trim());
const CHOICES: Record<"ssh" | "https", readonly [SignInChoice, string][]> = {
  ssh: [
    ["agent", "SSH agent"],
    ["identity", "Identity from the Keychain"],
  ],
  https: [
    ["helper", "Git credential helper"],
    ["token", "Sealed token"],
  ],
};

/** The choice in effect for `url`: the picked one if this scheme offers it, else the scheme's first. */
export function effectiveChoice(url: string, picked: SignInChoice): SignInChoice {
  const list = CHOICES[isHttps(url) ? "https" : "ssh"];
  return list.some(([c]) => c === picked) ? picked : (list[0]?.[0] ?? "agent");
}

/** The AuthDto and token the backend takes; the token only with `Token`. */
export function toAuth(url: string, v: SignInValue, named = false): { auth: AuthDto; token: string | null } {
  const c = effectiveChoice(url, v.choice);
  if (c === "identity") return { auth: { type: "Identity", value: v.identity }, token: null };
  // A named token (owner ruling S(c)) is the backend's to use when none is typed.
  if (c === "token") return { auth: { type: "Token" }, token: named && !v.token.trim() ? null : v.token };
  return { auth: { type: c === "helper" ? "CredentialHelper" : "Agent" }, token: null };
}

/** Why the sign-in is incomplete (null: complete). */
export function signInGap(url: string, v: SignInValue, named = false): string | null {
  const c = effectiveChoice(url, v.choice);
  if (c === "identity" && !v.identity) return "Choose an identity";
  if (c === "token" && !named && !v.token.trim()) return "Enter the access token";
  return null;
}

/** "Sign in to the remote" as the AddVault board draws it; the token is masked, and "Unseal" shows the typed value here
 * only, before it is sent. */
export function SignIn({
  url,
  value,
  onChange,
  tokenError,
  noIdentity,
  named,
}: Readonly<{
  url: string;
  value: SignInValue;
  onChange: (v: SignInValue) => void;
  tokenError?: string | null;
  /** Before setup there is no Keychain: ssh signs in with the agent only. */
  noIdentity?: boolean;
  /** The personal vault names this vault's token for every device (owner ruling S(c)): nothing to type. */
  named?: boolean;
}>) {
  const identities = useHosts((s) => s.identities).filter((i) => i.auth_type === "key");
  const [shown, setShown] = useState(false);
  const id = useId();
  const choice = effectiveChoice(url, value.choice);
  const host = url.trim().match(/^(?:[a-z+]+:\/\/)?(?:[^@/]*@)?([^:/]+)/i)?.[1] ?? "the repository";
  return (
    <div className="v-signin">
      <Segmented
        mode="radio"
        aria-label="Sign in with"
        options={CHOICES[isHttps(url) ? "https" : "ssh"]
          .filter(([c]) => !noIdentity || c !== "identity")
          .map(([c, label]) => ({ value: c, label }))}
        value={choice}
        onChange={(c) => onChange({ ...value, choice: c })}
      />
      {choice === "identity" && (
        <label>
          Identity
          <select value={value.identity} onChange={(e) => onChange({ ...value, identity: e.target.value })}>
            <option value="">{identities.length ? "Choose an identity" : "No identities in the Keychain yet"}</option>
            {identities.map((i) => (
              <option key={i.id} value={i.id}>
                {i.label} ({i.username})
              </option>
            ))}
          </select>
        </label>
      )}
      {choice === "agent" && (
        <span className="hint dim small">The SSH agent uses whatever key it holds for {host}.</span>
      )}
      {choice === "helper" && (
        <span className="hint dim small">Git asks its credential helper for {host}; nothing is stored here.</span>
      )}
      {choice === "token" && named && (
        <span className="hint dim small">
          Signs in with the access token from your personal vault, the one all your devices use. Nothing to type.
        </span>
      )}
      {choice === "token" && !named && (
        <>
          <label>
            Access token
            <span className="v-token">
              <input
                className="mono"
                type={shown ? "text" : "password"}
                autoComplete="off"
                spellCheck={false}
                value={value.token}
                aria-invalid={tokenError ? true : undefined}
                aria-describedby={tokenError ? `${id}-err` : `${id}-help`}
                onChange={(e) => onChange({ ...value, token: e.target.value })}
              />
              <IconButton
                icon="eye"
                label="Unseal access token"
                aria-pressed={shown}
                onClick={() => setShown((s) => !s)}
              />
            </span>
          </label>
          {tokenError && (
            <span className="err small" id={`${id}-err`}>
              {tokenError}
            </span>
          )}
          <span className="hint dim small" id={`${id}-help`}>
            Include your user name in the URL (https://you@host/…) if your server needs it. Sealed in your personal
            vault like a password; never written to the team's repository.
          </span>
        </>
      )}
    </div>
  );
}
