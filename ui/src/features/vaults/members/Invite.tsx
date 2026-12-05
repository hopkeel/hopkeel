import { useState } from "react";
import { commands, type InviteCreatedDto } from "../../../bindings";
import { copyText } from "../../../app/clipboard";
import { Icon } from "../../../app/icons";
import { errText, useHosts } from "../../../state/hosts";
import { Flyover, SecCard } from "../../hosts/common";
import { NearbyNotice, NearbySection } from "../../nearby/NearbySection";
import { useNearby } from "../../nearby/useNearby";
import { bumpMembers } from "./Members";
import "./members.css";

/** Invite person (M3Invite 2a, 2b; minimal team vaults): the joiner becomes a member; Hopkeel makes a one-time code
 * and the invite text that carries it. Both are shown once, here, and live only in this flyover's state: closing it drops them. */
export function Invite({ vaultId, onClose }: Readonly<{ vaultId: string; onClose: () => void }>) {
  const vault = useHosts((s) => s.vaults.find((v) => v.id === vaultId)?.name ?? "the vault");
  const [label, setLabel] = useState("");
  const [made, setMade] = useState<InviteCreatedDto | null>(null);
  const [copied, setCopied] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const who = label.trim();
  // The created invite also waits on this network while this panel is open (M3-R21).
  const nearby = useNearby(made ? { screen: "Invite", vault_id: vaultId, invite_id: made.id } : null);

  async function create() {
    if (busy) return;
    setBusy(true);
    setErr(null);
    try {
      setMade(await commands.createInvite(vaultId));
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
        <p className="v-note warn m-note">
          <Icon name="alert" />
          <span>Anyone with this invite can join as this person until you approve them. Send it privately.</span>
        </p>
      </Flyover>
    );

  return (
    <Flyover
      title="Invite person"
      subtitle={`to ${vault}`}
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void create()}>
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
        <span>First give them access to the vault on your sync server.</span>
      </p>
      <SecCard title="Who is this for?">
        <label>
          Name
          <input value={label} onChange={(e) => setLabel(e.target.value)} />
        </label>
        <span className="dim small">Only a label for you. They are checked when they ask to join.</span>
      </SecCard>
      <p className="dim small">
        They join as a member: they can see and change every host, key and password in this vault.
      </p>
    </Flyover>
  );
}
