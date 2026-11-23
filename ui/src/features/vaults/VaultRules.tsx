import { useId, useState, type ReactNode } from "react";
import { commands, type VaultSettingsDto, type VaultSummaryDto } from "../../bindings";
import { errText, useHosts } from "../../state/hosts";
import { setSetting, useSettings } from "../../state/tabs";
import { PERSONAL_COLOUR, TEAM_COLOURS, vaultInk } from "./colours";

/** The palette's names, in the board's order (OwnerVaultFocus I1). */
const SWATCHES: readonly { name: string; colour: (typeof TEAM_COLOURS)[number] }[] = [
  { name: "Violet", colour: TEAM_COLOURS[0] },
  { name: "Rose", colour: TEAM_COLOURS[2] },
  { name: "Lime", colour: TEAM_COLOURS[3] },
  { name: "Sky", colour: TEAM_COLOURS[1] },
  { name: "Sand", colour: TEAM_COLOURS[4] },
];

function Section({ title, children }: Readonly<{ title: string; children: ReactNode }>) {
  const id = useId();
  return (
    <section className="vs-card" aria-labelledby={id}>
      <div className="v-ch">
        <h3 id={id} className="v-h3">
          {title}
        </h3>
      </div>
      {children}
    </section>
  );
}

function Switch({
  label,
  sub,
  on,
  disabled,
  why,
  onToggle,
}: Readonly<{ label: string; sub: string; on: boolean; disabled?: boolean; why?: string; onToggle: () => void }>) {
  const whyId = useId();
  return (
    <div className="vs-r">
      <span>
        <span>{label}</span>
        <span className="dim small v-sub">{sub}</span>
        {disabled && why && (
          <span className="dim small v-sub" id={whyId}>
            {why}
          </span>
        )}
      </span>
      <span className="v-switch">
        <span>{on ? "On" : "Off"}</span>
        <button
          type="button"
          className="set-switch"
          role="switch"
          aria-checked={on}
          aria-label={label}
          disabled={disabled}
          aria-describedby={disabled && why ? whyId : undefined}
          onClick={onToggle}
        />
      </span>
    </div>
  );
}

/** Vault settings' own rules (owner R2 I1/I2): the dot colour (this device), "Ask before sending changes" (this device)
 * and "Only admins can add, change or remove keys and passwords" (the team's, set by an admin; members see it greyed with why). */
export function VaultRules({
  vault,
  settings,
  onChanged,
}: Readonly<{ vault: VaultSummaryDto; settings: VaultSettingsDto; onChanged: () => Promise<unknown> }>) {
  const colour = useSettings((s) => s.vaultColours[vault.id]) ?? PERSONAL_COLOUR;
  const refresh = useHosts((s) => s.refresh);
  const [err, setErr] = useState<string | null>(null);
  // The admin rule as just set, until the vault list says so.
  const [rule, setRule] = useState<boolean | null>(null);
  const adminOnly = rule ?? vault.admin_only_secrets;
  const run = async (f: () => Promise<unknown>) => {
    setErr(null);
    try {
      await f();
      return true;
    } catch (e) {
      setErr(errText(e));
      return false;
    }
  };
  return (
    <>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <Section title="Colour">
        <div className="vs-r">
          <span className="k">Dot colour</span>
          <div role="radiogroup" aria-label="Dot colour" className="vs-swatches">
            {SWATCHES.map((w) => (
              <label key={w.name} className="vs-swatch" style={vaultInk(w.colour)}>
                <input
                  type="radio"
                  name={`colour-${vault.id}`}
                  aria-label={w.name}
                  checked={colour === w.colour}
                  onChange={() =>
                    setSetting({ vaultColours: { ...useSettings.getState().vaultColours, [vault.id]: w.colour } })
                  }
                />
                <span className="vdot" aria-hidden="true" />
                <span className="small">{w.name}</span>
              </label>
            ))}
          </div>
        </div>
        <div className="vs-r">
          <span className="k">Preview</span>
          <span className="vs-preview">
            <span className="vdot" style={vaultInk(colour)} aria-hidden="true" />
            {vault.name}
          </span>
        </div>
      </Section>
      <Section title="Sending changes">
        {/* The device's choices can't be read: they fail safe (every change waits) until the file is fixed. */}
        {settings.prefs_error && (
          <p role="alert" className="err">
            {settings.prefs_error}
          </p>
        )}
        <Switch
          label="Ask before sending changes"
          sub="Other changes wait in the Sync center too. Keys and passwords always wait."
          on={settings.ask_before_sending}
          onToggle={() =>
            void run(() => commands.setSendReview(vault.id, !settings.ask_before_sending)).then(
              (ok) => ok && onChanged(),
            )
          }
        />
      </Section>
      <Section title="Keys and passwords">
        <Switch
          label="Only admins can add, change or remove keys and passwords"
          sub="Off by default. Members can still use them."
          on={adminOnly}
          disabled={!settings.can_rename}
          why="Only admins can change this."
          onToggle={() =>
            void run(() => commands.setAdminOnlySecrets(vault.id, !adminOnly)).then(async (ok) => {
              if (!ok) return;
              setRule(!adminOnly);
              await refresh();
              setRule(null);
            })
          }
        />
        {/* A rule turned on before it covered changing and removing (v1): admins update it in one click. */}
        {adminOnly && vault.admin_only_outdated && settings.can_rename && (
          <button
            type="button"
            className="btn btn-sm"
            onClick={() =>
              void run(() => commands.setAdminOnlySecrets(vault.id, true)).then(async (ok) => {
                if (ok) await refresh();
              })
            }
          >
            Update this rule to cover changing and removing credentials too
          </button>
        )}
      </Section>
    </>
  );
}
