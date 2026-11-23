import { useEffect, useState } from "react";
import { create } from "zustand";
import { commands, type InviteDto, type MemberRowDto, type MembersDto, type VaultSummaryDto } from "../../../bindings";
import { copyText } from "../../../app/clipboard";
import { Icon } from "../../../app/icons";
import { ItemMenu, isMenuKey, useItemMenu, type MenuItem } from "../../../app/ItemMenu";
import { errText } from "../../../state/hosts";
import { requestEditor } from "../../../state/ui";
import { Confirm } from "../../hosts/common";
import { NoticeRow } from "../NoticeRow";
import { WhoCanSee } from "../WhoCanSee";
import { CredentialsToRotate } from "./CredentialsToRotate";
import { ReencryptCard } from "./ReencryptCard";
import { RemovePerson } from "./RemovePerson";
import { rulesText } from "./rules";
import "./members.css";

/** Bumped after a member change (a flyover saved, someone removed): the page reloads its list. */
export const useMembersRev = create<{ rev: number }>(() => ({ rev: 0 }));
export const bumpMembers = () => useMembersRev.setState((s) => ({ rev: s.rev + 1 }));

const ROLE: Record<string, string> = { owner: "Owner", admin: "Admin", member: "Member" };
const day = (secs: number) => new Date(secs * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric" });

/** Vault › Members & access (M3Members A, M3Invite 2a): who is in the vault and what they can read. An admin gets
 * Invite…, Add person and each person's ⋯ menu; anyone else sees the same list, read-only. */
export function Members({ vault }: Readonly<{ vault: VaultSummaryDto }>) {
  const rev = useMembersRev((s) => s.rev);
  const [data, setData] = useState<{ m: MembersDto; invites: InviteDto[] } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [removing, setRemoving] = useState<MemberRowDto | null>(null);
  const [revoking, setRevoking] = useState<string | null>(null);
  const menu = useItemMenu();
  // Reload after a round (someone else's change) and after this device's own changes.
  const stamp = `${rev}:${JSON.stringify(vault.state)}`;
  useEffect(() => {
    let live = true;
    commands
      .listMembers(vault.id)
      .then(async (m) => ({ m, invites: m.can_edit ? await commands.listInvites(vault.id) : [] }))
      .then(
        (d) => live && (setData(d), setErr(null)),
        (e: unknown) => live && setErr(errText(e)),
      );
    return () => {
      live = false;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- stamp is the trigger: reload after a round or a change here
  }, [vault.id, stamp]);

  const admin = !!data?.m.can_edit;
  const items = (p: MemberRowDto): MenuItem[] => [
    {
      id: "edit",
      label: "Edit access…",
      onClick: () => requestEditor({ kind: "access", vaultId: vault.id, person: p.id }),
    },
    ...(p.you
      ? []
      : [
          {
            id: "replace",
            label: "Replace devices from key file…",
            onClick: () => requestEditor({ kind: "replace", vaultId: vault.id, person: p.id, name: p.name }),
          },
        ]),
    {
      id: "copy",
      label: "Copy key fingerprints",
      onClick: () => void copyText(`${p.name}: ${p.fingerprint}`).catch(() => {}),
    },
    ...(p.you
      ? []
      : [{ id: "rm", label: "Remove from vault…", danger: true, sep: true, onClick: () => setRemoving(p) }]),
  ];

  return (
    <div className="m-page">
      <div className="m-head">
        <h2 className="m-title">Members &amp; access</h2>
        {admin && (
          <>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => requestEditor({ kind: "invite", vaultId: vault.id })}
            >
              Invite…
            </button>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              onClick={() => requestEditor({ kind: "person", vaultId: vault.id })}
            >
              <Icon name="add" />
              Add person
            </button>
          </>
        )}
      </div>
      {admin && data && <OneAdmin vaultId={vault.id} members={data.m.members} />}
      <p className="m-lead dim">
        Admins read and change everything and manage people. Members get viewer or editor access per folder. Every
        change here is a signed change to members/ and access.toml.
        {data && !admin && " Only an admin can change members and access."}
      </p>
      <ReencryptCard vaultId={vault.id} />
      <CredentialsToRotate vault={vault} />
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      {!data && !err && <p className="dim">Loading…</p>}
      {data && (
        <table className="m-t" aria-label="Members">
          <thead>
            <tr>
              <th>Person</th>
              <th>Role</th>
              <th>Folders</th>
              <th>Devices</th>
              <th>Admin key</th>
              {admin && (
                <th>
                  <span className="v-sronly">Actions</span>
                </th>
              )}
            </tr>
          </thead>
          <tbody>
            {data.m.members.map((p) => (
              <tr
                key={p.id}
                onContextMenu={admin ? menu.onContextMenu(p.id) : undefined}
                onKeyDown={admin ? (e) => isMenuKey(e) && menu.onKey(p.id, e) : undefined}
              >
                <td className="m-name">{p.you ? "You" : p.name}</td>
                <td>
                  <span className="v-tag" data-role={p.role}>
                    {ROLE[p.role] ?? p.role}
                  </span>
                </td>
                <td>{rulesText(p.role, p.rules)}</td>
                <td>{p.devices}</td>
                <td className="v-fp mono">{p.fingerprint || "—"}</td>
                {admin && (
                  <td className="m-act">
                    <ItemMenu
                      m={menu}
                      id={p.id}
                      items={items(p)}
                      label={`More actions for ${p.you ? "you" : p.name}`}
                    />
                  </td>
                )}
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {admin && data && data.invites.length > 0 && (
        <section className="v-card m-inv" aria-label="Pending invites">
          <div className="v-ch">
            <h3 className="v-h3">Pending invites</h3>
          </div>
          <ul className="m-il">
            {data.invites.map((i) => (
              <li key={i.id}>
                <span>{rulesText("member", i.rules)}</span>
                <span className="dim small">
                  {i.state === "used"
                    ? "Used · approved, waiting to sync. To undo it, use Remove from vault once they're listed."
                    : i.state === "expired"
                      ? "Expired"
                      : `Valid until ${day(i.expires)}`}
                  {i.requests.length > 0 &&
                    ` · ${i.requests.length} ${i.requests.length === 1 ? "request" : "requests"} to answer`}
                </span>
                {/* A used invite has an approval: revoking can't turn anyone down any more. */}
                {i.state !== "used" && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    aria-label={`Revoke invite for ${rulesText("member", i.rules)}`}
                    onClick={() => setRevoking(i.id)}
                  >
                    Revoke…
                  </button>
                )}
              </li>
            ))}
          </ul>
        </section>
      )}
      <WhoCanSee />
      {removing && (
        <RemovePerson vault={vault} person={removing} onClose={() => setRemoving(null)} onRemoved={bumpMembers} />
      )}
      {revoking && (
        <Confirm
          title="Revoke this invite?"
          body="Its code stops working now. Anyone who already asked to join with it is turned down at the next sync."
          action="Revoke invite"
          onClose={() => setRevoking(null)}
          onConfirm={async () => {
            try {
              await commands.revokeInvite(revoking);
              bumpMembers();
              return null;
            } catch (e) {
              return errText(e);
            }
          }}
        />
      )}
    </div>
  );
}

/** M3Recovery 7: a team whose only admin loses every device has no way back, so say so while it can be fixed. "Make
 * someone admin…" opens Edit access for the first other member (Add person when there is none). */
function OneAdmin({ vaultId, members }: Readonly<{ vaultId: string; members: readonly MemberRowDto[] }>) {
  if (members.filter((m) => m.role === "admin" || m.role === "owner").length !== 1) return null;
  const other = members.find((m) => m.role !== "admin" && m.role !== "owner");
  return (
    <NoticeRow
      actions={
        <button
          type="button"
          className="link-btn"
          onClick={() =>
            requestEditor(other ? { kind: "access", vaultId, person: other.id } : { kind: "person", vaultId })
          }
        >
          Make someone admin…
        </button>
      }
    >
      Only one admin — add a second so the vault survives a lost device.
    </NoticeRow>
  );
}
