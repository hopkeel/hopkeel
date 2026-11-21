import { useState } from "react";
import { commands, type AccessRuleDto, type InviteCreatedDto } from "../../../bindings";
import { copyText } from "../../../app/clipboard";
import { Icon } from "../../../app/icons";
import { errText, useHosts } from "../../../state/hosts";
import { BlockedHint, Flyover, SecCard } from "../../hosts/common";
import { NearbyNotice, NearbySection } from "../../nearby/NearbySection";
import { useNearby } from "../../nearby/useNearby";
import { bumpMembers } from "./Members";
import { LEVELS, RulesCard, granted, planBlock, usePreview } from "./rules";
import "./members.css";

/** Invite… (M3Invite 2a, 2b): the admin picks folder access; Hopkeel makes a one-time code and the invite text that
 * carries it. Both are shown once, here, and live only in this flyover's state: closing it drops them. */
export function Invite({ vaultId, onClose }: Readonly<{ vaultId: string; onClose: () => void }>) {
  const vault = useHosts((s) => s.vaults.find((v) => v.id === vaultId)?.name ?? "the vault");
  const [label, setLabel] = useState("");
  const [rules, setRules] = useState<AccessRuleDto[]>([]);
  const [made, setMade] = useState<InviteCreatedDto | null>(null);
  const [copied, setCopied] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const plan = usePreview(vaultId, null, "member", rules);
  const block = planBlock(plan, rules);
  const who = label.trim();
  // The created invite also waits on this network while this panel is open (M3-R21).
  const nearby = useNearby(made ? { screen: "Invite", vault_id: vaultId, invite_id: made.id } : null);

  async function create() {
    if (block || busy) return;
    setBusy(true);
    setErr(null);
    try {
      setMade(await commands.createInvite(vaultId, granted(rules)));
      bumpMembers();
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  }

  if (made)
    return (
      <Flyover
        title={who ? `Invite for ${who}` : "Invite"}
        subtitle={vault}
        onClose={onClose}
        footer={
          <button type="button" className="btn btn-primary" onClick={onClose}>
            Done
          </button>
        }
      >
        <SecCard title="Code">
          <span className="m-code mono">{made.code}</span>
          <span className="dim small">Valid for 7 days · single use</span>
        </SecCard>
        <SecCard title="Invite">
          <pre className="m-text mono">{made.text}</pre>
          <span className="m-copy">
            <button
              type="button"
              className="btn btn-sm"
              onClick={() =>
                void copyText(made.text, 60_000).then(
                  () => setCopied(true),
                  () => setCopied(false),
                )
              }
            >
              Copy invite
            </button>
            {copied && (
              <span role="status" className="dim small">
                Copied
              </span>
            )}
          </span>
        </SecCard>
        <NearbyNotice n={nearby} side="listen" />
        <NearbySection
          n={nearby}
          side="listen"
          copy={{
            looking: `Nearby: waiting for ${who ? `${who}'s` : "their"} computer on this network`,
            note: "Stops when you close this panel.",
            delivered: "Their request arrived on this network",
          }}
        />
        <SecCard title={who ? `Access for ${who}` : "Access"}>
          {granted(rules).length === 0 && (
            <span className="dim small">No folders: they see nothing until you add some.</span>
          )}
          <ul className="m-acc">
            {granted(rules).map((r) => (
              <li key={r.area}>
                <span className="m-dot" data-level={r.level} aria-hidden="true" />
                <span className="mono">{r.area}</span>
                <span className="v-chip">{LEVELS.find(([l]) => l === r.level)?.[1]}</span>
              </li>
            ))}
          </ul>
        </SecCard>
        <p className="v-note warn m-note">
          <Icon name="alert" />
          <span>Anyone with this invite can join as this person until you approve them. Send it privately.</span>
        </p>
      </Flyover>
    );

  return (
    <Flyover
      title="Invite someone"
      subtitle={`to ${vault}`}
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
            onClick={() => void create()}
          >
            Create invite
          </button>
        </>
      }
    >
      {err && (
        <p role="alert" className="banner v-fail">
          {err}
        </p>
      )}
      <p className="v-note m-note">
        <Icon name="info" />
        <span>First give them access to the repository on your git server.</span>
      </p>
      <SecCard title="Who is this for?">
        <label>
          Name
          <input value={label} onChange={(e) => setLabel(e.target.value)} />
        </label>
        <span className="dim small">Only a label for you. They are checked when they ask to join.</span>
      </SecCard>
      <RulesCard title="Access" rules={rules} onChange={setRules} why={plan?.why ?? null} />
    </Flyover>
  );
}
