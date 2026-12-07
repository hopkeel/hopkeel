import { useEffect, useState } from "react";
import { create } from "zustand";
import { commands, type InviteDto, type MemberRowDto, type MembersDto, type VaultSummaryDto } from "../../../bindings";
import { copyText } from "../../../app/clipboard";
import { Icon } from "../../../app/icons";
import { ItemMenu, isMenuKey, useItemMenu, type MenuItem } from "../../../app/ItemMenu";
import { errText } from "../../../state/hosts";
import { requestEditor } from "../../../state/ui";
import { Confirm } from "../../hosts/common";
import { Callout } from "../../../app/Callout";
import { NoticeRow } from "../NoticeRow";
import { blockText } from "./editBlock";
import { WhoCanSee } from "../WhoCanSee";
import { CredentialsToRotate } from "./CredentialsToRotate";
import { ReencryptCard } from "./ReencryptCard";
import { RemovePerson } from "./RemovePerson";
import { RenameMember } from "./RenameMember";
import "./members.css";
import { MENU_ICON } from "../../../app/menuIcons";

/** Bumped after a member change (a flyover saved, someone removed): the page reloads its list. */
export const useMembersRev = create<{ rev: number }>(() => ({ rev: 0 }));
export const bumpMembers = () => useMembersRev.setState((s) => ({ rev: s.rev + 1 }));

const ROLE: Record<string, string> = { owner: "Owner", admin: "Admin", member: "Member" };
const day = (secs: number) => new Date(secs * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric" });

/** Vault › Members & access (board M3SimpleTeam 1–2): who is in the vault. Two roles: admins add and remove people
 * and make admins; every member sees and changes everything. Everyone sees Invite person, Add from key file and each
 * person's ⋯ menu; where this computer can't change members they are greyed, with why beside them (F3). */
export function Members({ vault }: Readonly<{ vault: VaultSummaryDto }>) {
  const rev = useMembersRev((s) => s.rev);
  const [data, setData] = useState<{ m: MembersDto; invites: InviteDto[] } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [removing, setRemoving] = useState<MemberRowDto | null>(null);
  const [renaming, setRenaming] = useState<MemberRowDto | null>(null);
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
  // F3: the actions stay, greyed, with why (never just gone).
  const why = data?.m.blocked ? blockText(data.m.blocked) : null;
  const off = admin ? {} : { disabled: why ?? "Only admins change members." };
  const setRole = (p: MemberRowDto, role: "admin" | "member") =>
    void commands.setMemberRole(vault.id, p.id, role).then(
      () => (setErr(null), bumpMembers()),
      (e: unknown) => setErr(errText(e)),
    );
  const items = (p: MemberRowDto): MenuItem[] => [
    { id: "rename", label: "Rename…", icon: MENU_ICON.none, onClick: () => setRenaming(p), ...off },
    p.role === "admin"
      ? { id: "role", label: "Make member", icon: MENU_ICON.none, onClick: () => setRole(p, "member"), ...off }
      : { id: "role", label: "Make admin", icon: MENU_ICON.none, onClick: () => setRole(p, "admin"), ...off },
    ...(p.you
      ? []
      : [
          {
            id: "replace",
            label: "Replace devices from key file…",
            icon: MENU_ICON.none,
            onClick: () => requestEditor({ kind: "replace", vaultId: vault.id, person: p.id, name: p.name }),
            ...off,
          },
        ]),
    {
      id: "copy",
      label: "Copy device fingerprints",
      icon: MENU_ICON.copy,
      onClick: () => void copyText(p.fingerprints.join("\n")).catch(() => {}),
    },
    ...(p.you
      ? []
      : [
          {
            id: "rm",
            label: "Remove from vault…",
            icon: MENU_ICON.delete,
            danger: true,
            sep: true,
            onClick: () => setRemoving(p),
            ...off,
          },
        ]),
  ];

  return (
    <div className="m-page">
      <div className="m-head">
        <h2 className="m-title">Members &amp; access</h2>
      </div>
      <p className="m-lead dim">
        Everyone in this vault can see and change every host, key and password. Admins also add and remove people.
      </p>
      {data && <MemberActions vaultId={vault.id} why={admin ? null : why} />}
      {admin && data && <OneAdmin members={data.m.members} />}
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
              <th>Devices</th>
              <th>Role</th>
              <th>
                <span className="v-sronly">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {data.m.members.map((p) => (
              <tr
                key={p.id}
                onContextMenu={menu.onContextMenu(p.id)}
                onKeyDown={(e) => isMenuKey(e) && menu.onKey(p.id, e)}
              >
                <td className="m-name">{p.you ? "You" : p.name}</td>
                <td className="dim">{p.devices === 1 ? "1 device" : `${p.devices} devices`}</td>
                <td>
                  <span className="v-tag" data-role={p.role}>
                    {ROLE[p.role] ?? p.role}
                  </span>
                </td>
                <td className="m-act">
                  <ItemMenu m={menu} id={p.id} items={items(p)} label={`More actions for ${p.you ? "you" : p.name}`} />
                </td>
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
                <span>{`Invite from ${day(i.created)}`}</span>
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
                    aria-label={`Revoke invite from ${day(i.created)}`}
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
      {renaming && data && (
        <RenameMember
          vaultId={vault.id}
          vaultName={vault.name}
          person={renaming}
          members={data.m.members}
          onClose={() => setRenaming(null)}
          onDone={bumpMembers}
        />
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

/** Invite person and Add from key file; greyed with `why` beside them when this computer can't use them. */
function MemberActions({ vaultId, why }: Readonly<{ vaultId: string; why: string | null }>) {
  const describe = why ? { "aria-describedby": "m-why" } : {};
  return (
    <>
      <div className="m-acts">
        <button
          type="button"
          className="btn btn-sm btn-primary"
          disabled={!!why}
          {...describe}
          onClick={() => requestEditor({ kind: "invite", vaultId })}
        >
          <Icon name="add" />
          Invite person
        </button>
        <button
          type="button"
          className="btn btn-sm"
          disabled={!!why}
          {...describe}
          onClick={() => requestEditor({ kind: "person", vaultId })}
        >
          Add from key file…
        </button>
      </div>
      {why && (
        <Callout id="m-why" icon="info">
          {why}
        </Callout>
      )}
    </>
  );
}

/** M3Recovery 7: a team whose only admin loses every device has no way back, so say so while it can be fixed. */
function OneAdmin({ members }: Readonly<{ members: readonly MemberRowDto[] }>) {
  if (members.filter((m) => m.role === "admin" || m.role === "owner").length !== 1) return null;
  return (
    <NoticeRow>
      Only one admin — make a second one (a person's ⋯ › Make admin) so the vault survives a lost device.
    </NoticeRow>
  );
}
