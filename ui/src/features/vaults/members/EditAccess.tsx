import { useEffect, useState } from "react";
import { commands, type AccessRuleDto, type MemberRole, type MemberRowDto } from "../../../bindings";
import { errText, useHosts } from "../../../state/hosts";
import { BlockedHint, Flyover, SecCard } from "../../hosts/common";
import { bumpMembers } from "./Members";
import { PlanNote, RulesCard, granted, planBlock, usePreview } from "./rules";
import "./members.css";

type Loaded = { p: MemberRowDto; toml: string };
const ROLES = ["member", "admin"] as const;
const STEP: Partial<Record<string, number>> = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 };

/** Edit access… (M3Members B): a person's role and per-folder rules in plain words; the raw access.toml stays behind
 * "Show as access.toml". Saving is one signed commit with its re-encryption. */
export function EditAccess({
  vaultId,
  person,
  onClose,
}: Readonly<{ vaultId: string; person: string; onClose: () => void }>) {
  const vault = useHosts((s) => s.vaults.find((v) => v.id === vaultId)?.name ?? "the vault");
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    commands.listMembers(vaultId).then(
      (m) => {
        const p = m.members.find((x) => x.id === person);
        if (!live) return;
        if (p) setLoaded({ p, toml: m.access_toml });
        else setErr("This person is no longer a member.");
      },
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
  }, [vaultId, person]);
  if (!loaded)
    return (
      <Flyover title="Edit access" subtitle={`in ${vault}`} onClose={onClose}>
        {err ? (
          <p role="alert" className="err">
            {err}
          </p>
        ) : (
          <p className="dim">Loading…</p>
        )}
      </Flyover>
    );
  return <Form vaultId={vaultId} vault={vault} loaded={loaded} onClose={onClose} />;
}

function Form({
  vaultId,
  vault,
  loaded: { p, toml },
  onClose,
}: Readonly<{ vaultId: string; vault: string; loaded: Loaded; onClose: () => void }>) {
  const [role, setRole] = useState<MemberRole>(p.role === "member" ? "member" : "admin");
  const [rules, setRules] = useState<AccessRuleDto[]>(p.rules);
  const [raw, setRaw] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const plan = usePreview(vaultId, p.id, role, rules);
  const who = p.you ? "you" : p.name;
  const block = planBlock(plan, role === "admin" ? [] : rules);
  async function save() {
    if (block || busy) return;
    setBusy(true);
    setErr(null);
    try {
      await commands.editAccess(vaultId, p.id, role, role === "admin" ? [] : granted(rules));
      bumpMembers();
      onClose();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  }
  return (
    <Flyover
      title={p.you ? "You" : p.name}
      subtitle={`access in ${vault}`}
      onClose={onClose}
      footer={
        <>
          <BlockedHint reason={block} />
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy || !!block}
            title={block ?? undefined}
            onClick={() => void save()}
          >
            Save
          </button>
        </>
      }
    >
      {err && (
        <p role="alert" className="banner v-fail">
          {err}
        </p>
      )}
      <SecCard title="Role in this vault">
        <div className="seg m-role" role="radiogroup" aria-label="Role in this vault">
          {ROLES.map((r) => (
            <button
              key={r}
              type="button"
              role="radio"
              aria-checked={role === r}
              tabIndex={role === r ? 0 : -1}
              onClick={() => setRole(r)}
              onKeyDown={(e) => {
                // A radio group (A-03): one Tab stop; the arrows move and choose.
                const step = STEP[e.key];
                if (!step) return;
                e.preventDefault();
                const next = ROLES[(ROLES.indexOf(r) + step + ROLES.length) % ROLES.length] ?? r;
                setRole(next);
                const to = e.currentTarget.parentElement?.querySelector<HTMLElement>(`[data-role="${next}"]`);
                to?.focus();
              }}
              data-role={r}
            >
              {r === "member" ? "Member" : "Admin"}
            </button>
          ))}
        </div>
        <span className="dim small">Admins read and change everything and manage people.</span>
      </SecCard>
      <RulesCard
        title="Folders"
        rules={rules}
        onChange={setRules}
        why={plan?.why ?? null}
        disabled={role === "admin"}
      />
      <PlanNote plan={plan} mode="change" who={`${p.you ? "your" : `${p.name}'s`} devices`} />
      <button type="button" className="btn btn-sm m-raw" aria-expanded={raw} onClick={() => setRaw(!raw)}>
        Show as access.toml
      </button>
      {raw && (
        <pre className="m-toml mono" aria-label={`access.toml after ${who}'s change`}>
          {plan?.toml ?? (plan?.why ? `# not valid yet: ${plan.why}\n${toml}` : "# checking…")}
        </pre>
      )}
    </Flyover>
  );
}
