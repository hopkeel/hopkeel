import { useEffect, useId, useState, type ReactNode } from "react";
import { commands, type TotpCode, type TotpTarget } from "../../bindings";
import { errText, mutate, secretBlock, useHosts } from "../../state/hosts";
import { useFirstSecret } from "../vaults/FirstSecret";
import { InfoTip } from "../../app/InfoTip";
import { BlockedHint, InheritRow } from "../hosts/common";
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

/** Paste a key or link; the input is a password field, cleared once saved. */
function PasteKey({
  target,
  onSaved,
  onCancel,
  whyId,
}: Readonly<{
  target: TotpTarget;
  onSaved: () => void;
  onCancel?: () => void;
  /** The admin-only rule's hint: set, the key can't be pasted. */
  whyId?: string;
}>) {
  const [input, setInput] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const first = useFirstSecret();
  // Through mutate: the host list refreshes, so the rail card and palette see the new code at once.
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
    const e = await mutate(() => commands.setTotp(target, input));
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
          disabled={!!whyId}
          aria-describedby={whyId}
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
  // The admin-only rule, in the vault that holds the key: no key set, replaced or removed.
  const why = useHosts((s) => {
    if (!target) return null;
    const vault =
      target.type === "Folder"
        ? target.value.vault_id
        : (target.type === "Host" ? s.hosts : s.identities).find((x) => x.id === target.value)?.vault_id;
    return secretBlock(s.vaults, vault);
  });
  const whyId = useId();
  const held = why ? whyId : undefined;
  const [replacing, setReplacing] = useState(false);
  const [removeErr, setRemoveErr] = useState<string | null>(null);
  const own = code?.from.type === "Own";
  const inherited = code && !own ? { value: formatCode(code.code), from: fromText(code.from) } : null;
  const remove = async () => {
    if (!target) return;
    const e = await mutate(() => commands.removeTotp(target));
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
                <button
                  type="button"
                  className="btn btn-sm"
                  disabled={!!held}
                  aria-describedby={held}
                  onClick={() => setReplacing(true)}
                >
                  Replace…
                </button>
                <button
                  type="button"
                  className="btn btn-sm btn-danger"
                  aria-label="Remove one-time code"
                  disabled={!!held}
                  aria-describedby={held}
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
                whyId={held}
              />
            )}
            <BlockedHint id={whyId} reason={why} />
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
