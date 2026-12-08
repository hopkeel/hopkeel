import type { VaultOverviewDto } from "../../bindings";
import { openJoin } from "../vaults/join/JoinVault";
import { openVault } from "../vaults/store";
import { MemberRoutes } from "./MemberRoutes";

const server = (url: string | null) => url?.match(/^(?:[a-z+]+:\/\/)?(?:[^@/]*@)?([^:/]+)/i)?.[1] ?? "None";
const when = (secs: number) =>
  new Date(secs * 1000).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });

/** Board FirstRunNotMember: a team vault on this computer that doesn't list it. What that means, the two ways in, and
 * the facts it can still show. */
export function NotMember({ o }: Readonly<{ o: VaultOverviewDto }>) {
  const s = o.summary;
  const admins = o.members.filter((m) => m.role === "admin" || m.role === "owner").map((m) => m.name);
  return (
    <section className="fr-guide" aria-labelledby="fr-nm-h">
      <h3 id="fr-nm-h">This computer isn't a member of {s.name} yet</h3>
      <p className="dim">
        You can see who's in the vault and when it changed, but nothing in it opens here, and you can't make changes,
        until this computer is added. Nothing is wrong with the vault.
      </p>
      <MemberRoutes
        pairText="Pair this computer with that device: this computer shows a code, you approve it there in Settings › Devices › Add device."
        inviteText="Paste it to ask to join. You'll see the vault here as soon as an admin approves."
        onInvite={() => openJoin({ vaultId: s.id })}
      />
      <p className="fr-small dim">
        Not yours to join?{" "}
        <button type="button" className="link-btn" onClick={() => openVault(s.id, "settings")}>
          Remove it from this computer
        </button>
      </p>
      <dl className="v-kv">
        <dt>Server</dt>
        <dd>{server(s.remote)}</dd>
        <dt>Admins</dt>
        <dd>{admins.join(", ") || "None listed"}</dd>
        {o.trusted_head && (
          <>
            <dt>Last change</dt>
            <dd>{when(o.trusted_head.time)}</dd>
          </>
        )}
      </dl>
    </section>
  );
}
