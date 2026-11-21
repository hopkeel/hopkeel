import { useEffect, useId, useState } from "react";
import { commands, type AccessRuleDto, type LevelDto, type MemberRole } from "../../../bindings";
import { Icon, IconButton } from "../../../app/icons";
import { errText } from "../../../state/hosts";

export const LEVELS: readonly [LevelDto, string, string][] = [
  ["viewer", "Viewer", "Connect and use secrets; no changes"],
  ["editor", "Editor", "Connect, and change hosts and secrets"],
  ["none", "No access", "Not shown to them"],
];

/** `prod`, ` prod// ` → `prod/`: the folder form a rule shows. Core checks the name (and lowercases it). */
export const areaOf = (typed: string) => {
  const t = typed.trim().replace(/\/+$/, "");
  return t ? `${t}/` : "";
};

/** What Save sends: every rule but "No access". */
export const granted = (rules: readonly AccessRuleDto[]) => rules.filter((r) => r.level !== "none");

/** "prod/ viewer · staging/ editor"; an admin reads everything. */
export const rulesText = (role: string, rules: readonly AccessRuleDto[]) =>
  role === "admin" || role === "owner"
    ? "Everything"
    : granted(rules)
        .map((r) => `${r.area} ${r.level}`)
        .join(" · ") || "No access";

const PAUSE_MS = 250;

/**
 * What saving `rules` would re-encrypt for `person` (null: someone new), asked of core after a pause: its count, or why
 * core refuses the rules (a folder name that is not plain ASCII, a reserved name, a rule twice). Stale answers drop.
 */
export function usePreview(vaultId: string, person: string | null, role: MemberRole, rules: readonly AccessRuleDto[]) {
  const key = JSON.stringify([vaultId, person, role, granted(rules)]);
  const [res, setRes] = useState<{ key: string; secrets: number | null; why: string | null } | null>(null);
  useEffect(() => {
    let live = true;
    const t = setTimeout(() => {
      commands.previewAccess(vaultId, person, role, granted(rules)).then(
        (plan) => live && setRes({ key, secrets: plan.secrets, why: null }),
        (e: unknown) => live && setRes({ key, secrets: null, why: errText(e) }),
      );
    }, PAUSE_MS);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [key, vaultId, person, role, rules]);
  return res?.key === key ? res : null;
}

/** The per-folder rules of Edit access, Add person and Invite… (M3Members B): one row per folder, its level in words. */
export function RulesCard({
  title,
  rules,
  onChange,
  why,
  disabled,
}: Readonly<{
  title: string;
  rules: readonly AccessRuleDto[];
  onChange: (rules: AccessRuleDto[]) => void;
  /** Core's reason the rules are refused, shown under them. */
  why: string | null;
  disabled?: boolean;
}>) {
  const id = useId();
  const [typed, setTyped] = useState("");
  const add = () => {
    const area = areaOf(typed);
    if (!area || rules.some((r) => r.area === area)) return setTyped("");
    onChange([...rules, { area, level: "viewer" }]);
    setTyped("");
  };
  return (
    <section className="sec-card m-rules" aria-labelledby={id}>
      <div className="sec-head">
        <h3 id={id}>{title}</h3>
      </div>
      {disabled ? (
        <p className="sec-empty dim small">Admins read and change every folder.</p>
      ) : (
        <ul className="m-rl">
          {rules.map((r) => (
            <li key={r.area} className="m-rr">
              <span className="m-dot" data-level={r.level} aria-hidden="true" />
              <span className="m-ra">
                <span className="mono">{r.area}</span>
                <span className="dim small">{LEVELS.find(([l]) => l === r.level)?.[2]}</span>
              </span>
              <select
                aria-label={`Access to ${r.area}`}
                value={r.level}
                onChange={(e) => {
                  const level = LEVELS.find(([l]) => l === e.target.value)?.[0] ?? "none";
                  onChange(rules.map((x) => (x.area === r.area ? { ...x, level } : x)));
                }}
              >
                {LEVELS.map(([l, label]) => (
                  <option key={l} value={l}>
                    {label}
                  </option>
                ))}
              </select>
              <IconButton
                icon="remove"
                label={`Remove ${r.area}`}
                onClick={() => onChange(rules.filter((x) => x.area !== r.area))}
              />
            </li>
          ))}
          <li className="m-rr m-add">
            <span className="m-dot" data-level="new" aria-hidden="true" />
            <input
              className="mono"
              aria-label="Add a folder"
              placeholder="Add a folder, e.g. prod/"
              spellCheck={false}
              value={typed}
              onChange={(e) => setTyped(e.target.value)}
              onKeyDown={(e) => {
                if (e.key !== "Enter") return;
                e.preventDefault();
                add();
              }}
            />
            <IconButton icon="add" label="Add folder" disabled={!typed.trim()} onClick={add} />
          </li>
        </ul>
      )}
      {why && (
        <p role="alert" className="err small m-why">
          {why}
        </p>
      )}
    </section>
  );
}

/** "Saving re-encrypts N secrets so <who> can read them" (or that nothing needs it), from core's preview. */
export function PlanNote({
  plan,
  who,
  verb = "Saving",
}: Readonly<{ plan: { secrets: number | null; why: string | null } | null; who: string; verb?: string }>) {
  if (!plan || plan.why || plan.secrets === null) return null;
  const n = plan.secrets;
  return (
    <p className="v-note m-note" role="status">
      <Icon name="info" />
      <span>
        {n === 0
          ? `${verb} re-encrypts nothing: ${who} can read the same secrets as before.`
          : `${verb} re-encrypts ${n} ${n === 1 ? "secret" : "secrets"} so ${who} can read them, in the same commit.`}
      </span>
    </p>
  );
}
