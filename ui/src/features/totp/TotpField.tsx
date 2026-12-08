import { useEffect, useState, type ReactNode } from "react";
import { commands, type TotpCode, type TotpTarget } from "../../bindings";
import { attempt, errText, mutate, useHosts } from "../../state/hosts";
import { outcome } from "../../app/toast";
import { useFirstSecret } from "../vaults/FirstSecret";
import { InfoTip } from "../../app/InfoTip";
import { InheritRow } from "../hosts/common";
import { CodeRing } from "./CodeRing";
import { TOTP_RISK, formatCode, fromText, useTotpCode } from "./useTotpCode";
import "../settings/settings.css";
import "./totp.css";

const LABEL = "One-time code (TOTP)";

/** Seconds left on `code`, ticking once a second while shown. */
function useSecondsLeft(code: TotpCode | null | undefined) {
  const [left, setLeft] = useState(code?.remaining ?? 0);
  const [seen, setSeen] = useState(code);
  if (seen !== code) {
    setSeen(code);
    setLeft(code?.remaining ?? 0);
  }
  useEffect(() => {
    if (!code) return;
    const t = setInterval(() => setLeft((l) => Math.max(1, l - 1)), 1000);
    return () => clearInterval(t);
  }, [code]);
  return left;
}

/** The live code with its ring and seconds left. */
function CodeBox({ code, children }: { code: TotpCode; children?: ReactNode }) {
  const left = useSecondsLeft(code);
  return (
    <div className="totp-box">
      <CodeRing key={code.code + code.remaining} period={code.period} remaining={code.remaining} />
      <span className="totp-code" aria-label={`Current code ${code.code.split("").join(" ")}`}>
        {formatCode(code.code)}
      </span>
      <span className="totp-note">{left} s</span>
      <span className="grow" />
      {children}
    </div>
  );
}

/** Whose code it is, in a toast: the host's or identity's label, or the folder's name. */
function ownerName(t: TotpTarget): string {
  const { hosts, identities } = useHosts.getState();
  if (t.type === "Folder") return t.value.path[t.value.path.length - 1] ?? "the top level";
  const list: readonly { id: string; label: string }[] = t.type === "Host" ? hosts : identities;
  return list.find((x) => x.id === t.value)?.label ?? (t.type === "Host" ? "this host" : "this identity");
}

/** Paste a key or link; the input is a password field, cleared once saved. */
function PasteKey({
  target,
  onSaved,
  onCancel,
}: Readonly<{
  target: TotpTarget;
  onSaved: () => void;
  onCancel?: () => void;
}>) {
  const [input, setInput] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const first = useFirstSecret();
  // Through attempt: the host list refreshes, so the rail card and palette see the new code at once.
  const save = async () => {
    // A secret into a team vault: the first-secret confirm first (owner R2 F5). The key stays with its host or
    // identity, so there is no Personal choice; an identity's hosts widen who reads it, so no one is named.
    const { hosts, identities } = useHosts.getState();
    const owner =
      target.type === "Host" ? hosts.find((h) => h.id === target.value) : identities.find((i) => i.id === target.value);
    if (owner) {
      try {
        const answer = await first.ask({
          vaultId: owner.vault_id,
          name: `the one-time code key for ${owner.label}`,
          ...("folder" in owner ? { folder: owner.folder } : { used: true }),
          personal: false,
        });
        if (answer === "cancel") return;
      } catch (x) {
        return setErr(errText(x));
      }
    }
    const name = ownerName(target);
    const e = outcome(
      await attempt(() => commands.setTotp(target, input)),
      `Saved the two-step code for ${name}`,
      `Couldn't save the two-step code for ${name}`,
    );
    setErr(e);
    if (e) return;
    setInput("");
    if (owner) first.confirmed(owner.vault_id);
    onSaved();
  };
  return (
    <>
      <div className="totp-paste">
        <input
          type="password"
          autoComplete="off"
          spellCheck={false}
          aria-label="Paste key or otpauth:// link"
          placeholder="Paste key or otpauth:// link"
          value={input}
          aria-invalid={err !== null}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            // Inside the editor's form: Enter saves the key, not the whole form.
            if (e.key === "Enter") {
              e.preventDefault();
              if (input.trim()) void save();
            }
          }}
        />
        <button
          type="button"
          className="btn"
          aria-label="Save one-time code key"
          disabled={!input.trim()}
          onClick={() => void save()}
        >
          Save
        </button>
        {onCancel && (
          <button type="button" className="btn" onClick={onCancel}>
            Cancel
          </button>
        )}
      </div>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      {first.dialog}
    </>
  );
}

/** "Fill in the code when the server asks" and "Send automatically". */
function FillOptions({ target, code, onChange }: { target: TotpTarget; code: TotpCode; onChange: () => void }) {
  const [err, setErr] = useState<string | null>(null);
  const set = async (autofill: boolean, autoSend: boolean) => {
    // A switch: no toast, its own state shows it.
    const e = await mutate(() => commands.setTotpOptions(target, autofill, autoSend));
    setErr(e);
    if (!e) onChange();
  };
  return (
    <>
      <div className="totp-opt">
        <div className="totp-opt-text">
          <span>Fill in the code when the server asks</span>
          <span className="totp-note">
            Matches prompts like “Verification code:” or “OTP:”. Other prompts are never filled.
          </span>
        </div>
        <button
          type="button"
          className="set-switch"
          role="switch"
          aria-checked={code.autofill}
          aria-label="Fill in the code when the server asks"
          onClick={() => void set(!code.autofill, code.auto_send)}
        />
      </div>
      <label className="totp-send">
        <input
          type="checkbox"
          checked={code.auto_send}
          disabled={!code.autofill}
          onChange={(e) => void set(code.autofill, e.target.checked)}
        />
        Send automatically
        <span className="totp-note">— the prompt doesn't appear; a rejected code shows it.</span>
      </label>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
    </>
  );
}

/** The editors' one-time-code field. `target` null: the host or identity is not saved yet. Must be memoised. */
export function TotpField({ target }: { target: TotpTarget | null }) {
  const { code, err, reload } = useTotpCode(target);
  const [replacing, setReplacing] = useState(false);
  const [removeErr, setRemoveErr] = useState<string | null>(null);
  const own = code?.from.type === "Own";
  const inherited = code && !own ? { value: formatCode(code.code), from: fromText(code.from) } : null;
  const remove = async () => {
    if (!target) return;
    const name = ownerName(target);
    const e = outcome(
      await attempt(() => commands.removeTotp(target)),
      `Removed the two-step code for ${name}`,
      `Couldn't remove the two-step code for ${name}`,
    );
    setRemoveErr(e);
    if (!e) reload();
  };

  return (
    <InheritRow
      label={LABEL}
      own={own}
      inherited={inherited}
      info={
        <InfoTip label="About one-time codes">
          Secret sealed in the vault (like passwords). Paste a key or an <code>otpauth://</code> link; 6 or 8 digits, 30
          s, SHA-1/256/512. A host uses its own code, else its identity's, else the nearest folder's.
        </InfoTip>
      }
    >
      <div className="totp-field">
        {!target ? (
          <span className="totp-note">Save first to add a one-time code.</span>
        ) : code === undefined && !err ? (
          <span className="totp-note">Loading…</span>
        ) : (
          <>
            {code && !own && <CodeBox code={code} />}
            {own && code && !replacing ? (
              <CodeBox code={code}>
                <button type="button" className="btn btn-sm" onClick={() => setReplacing(true)}>
                  Replace…
                </button>
                <button
                  type="button"
                  className="btn btn-sm btn-danger"
                  aria-label="Remove one-time code"
                  onClick={() => void remove()}
                >
                  Remove
                </button>
              </CodeBox>
            ) : (
              <PasteKey
                target={target}
                onSaved={() => {
                  setReplacing(false);
                  reload();
                }}
                onCancel={replacing ? () => setReplacing(false) : undefined}
              />
            )}
            {own && code && <FillOptions target={target} code={code} onChange={reload} />}
            {/* Plain for now; the warning style once team vaults exist. */}
            <p className="note">{TOTP_RISK}</p>
          </>
        )}
        {(err || removeErr) && (
          <p role="alert" className="err">
            {err ?? removeErr}
          </p>
        )}
      </div>
    </InheritRow>
  );
}
