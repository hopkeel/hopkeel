import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { create } from "zustand";
import { JOIN_EVENT, commands, type AccessRuleDto, type JoinEvent, type JoinRequestDto } from "../../../bindings";
import { errText, useHosts } from "../../../state/hosts";
import { Confirm } from "../../hosts/common";
import { brief, notify, useNotices } from "../../notify/store";
import { bumpMembers } from "../members/Members";
import { dropJoinPrefill } from "./JoinVault";
import { LEVELS, PlanNote, granted } from "../members/rules";
import { ReceivedChip } from "../../nearby/NearbySection";
import { receivedNearby } from "../../nearby/useNearby";
import "../members/members.css";
import "./join.css";

/** A join request as the admin's card and confirm show it. Public facts only: names and fingerprints. */
export type Asked = { vault_id: string; vault_name: string; invite_id: string; request: JoinRequestDto };
type Ask = (Asked & { kind: "approve" | "decline" }) | null;
export const useJoinAsk = create<{ ask: Ask }>(() => ({ ask: null }));

const key = (requestId: string) => `join:${requestId}`;
/** "Pq6s…Bv7r": enough to recognise on the card beside its actions; the confirm shows it whole. */
const shortFp = (fp: string) => {
  const t = fp.replace(/^SHA256:/, "").replace(/\s+/g, "");
  return t.length > 10 ? `${t.slice(0, 4)}…${t.slice(-4)}` : fp;
};

/** The admin's action item for a request (M3Invite 4): Approve… and Decline, as text; each asks first. */
function post(a: Asked) {
  const r = a.request;
  const dev = r.devices[0];
  // Re-raised (after a lock, or the same ref with another bundle): the card shows this request, never an older one.
  const old = notify.find(key(r.request_id));
  if (old) notify.resolve(old);
  notify.post({
    key: key(r.request_id),
    kind: "action",
    title: `${brief(r.name)} wants to join ${brief(a.vault_name)}`,
    // The device that asked leads the line, as on the board; the vault is in the title.
    source: dev ? `${dev.name} · ${shortFp(dev.fingerprint)}` : a.vault_name,
    glyph: "lock",
    link: { vault: { id: a.vault_id, section: "members" } },
    place: `${a.vault_name} › Members & access`,
    actions: [
      {
        label: "Approve…",
        primary: true,
        dialog: true,
        run: () => useJoinAsk.setState({ ask: { ...a, kind: "approve" } }),
      },
      { label: "Decline", dialog: true, run: () => useJoinAsk.setState({ ask: { ...a, kind: "decline" } }) },
    ],
  });
}

function resolve(requestId: string) {
  const id = notify.find(key(requestId));
  if (id) notify.resolve(id);
  if (useJoinAsk.getState().ask?.request.request_id === requestId) useJoinAsk.setState({ ask: null });
}

/** What a join event does here: an admin's request card comes and goes; a joiner hears Approved or Declined. */
export function onJoin(ev: JoinEvent) {
  const base = { glyph: "lock" as const, actions: [] };
  switch (ev.type) {
    case "Request":
      return post(ev);
    case "Withdrawn":
      return resolve(ev.request_id);
    case "Failed":
      return void notify.post({
        ...base,
        key: `join-failed:${ev.vault_id}:${ev.reason}`,
        kind: "notice",
        source: ev.vault_name,
        title: brief(ev.reason),
        link: { vault: { id: ev.vault_id, section: "members" } },
      });
    case "Approved":
    case "Declined":
      void useHosts.getState().refresh();
      return void notify.post({
        ...base,
        kind: "notice",
        source: ev.vault_name,
        title:
          ev.type === "Approved"
            ? `You joined ${brief(ev.vault_name)}`
            : `${brief(ev.vault_name)} didn't approve your request to join`,
        link: { vault: { id: ev.vault_id, section: "overview" } },
      });
  }
}

const TYPES = new Set(["Request", "Withdrawn", "Failed", "Approved", "Declined"]);
function isJoinEvent(p: unknown): p is JoinEvent {
  if (typeof p !== "object" || p === null || !("type" in p) || !TYPES.has(String(p.type))) return false;
  if (!("vault_id" in p) || typeof p.vault_id !== "string") return false;
  if (p.type !== "Request") return true;
  const r = "request" in p ? p.request : null;
  return (
    typeof r === "object" &&
    r !== null &&
    "request_id" in r &&
    typeof r.request_id === "string" &&
    "digest" in r &&
    typeof r.digest === "string" &&
    "devices" in r &&
    Array.isArray(r.devices)
  );
}

/** Requests matched before this window listened (a Request is raised once): from each admin vault's invites. */
async function seed() {
  const vaults = useHosts.getState().vaults.filter((v) => v.role === "admin");
  for (const v of vaults) {
    const invites = await commands.listInvites(v.id).catch(() => []);
    for (const i of invites)
      for (const request of i.requests) post({ vault_id: v.id, vault_name: v.name, invite_id: i.id, request });
  }
}

/** Follows join events and shows the Approve / Decline confirms. Mount once, while unlocked. */
export function JoinHost() {
  const ask = useJoinAsk((s) => s.ask);
  const loaded = useHosts((s) => s.loaded);
  useEffect(() => {
    const un = listen<unknown>(JOIN_EVENT, ({ payload }) => void (isJoinEvent(payload) && onJoin(payload))).catch(
      () => null,
    );
    return () => void un.then((f) => f?.());
  }, []);
  useEffect(() => {
    if (loaded) void seed();
  }, [loaded]);
  // Locked (unmounted): Rust drops what it held and raises it again later, so no card outlives this host.
  useEffect(
    () => () => {
      useJoinAsk.setState({ ask: null });
      dropJoinPrefill();
      receivedNearby.clear();
      for (const n of useNotices.getState().items) if (n.key?.startsWith("join:")) notify.resolve(n.id);
    },
    [],
  );
  const close = () => useJoinAsk.setState({ ask: null });
  if (!ask) return null;
  return ask.kind === "approve" ? (
    <Approve key={ask.request.request_id} a={ask} onClose={close} />
  ) : (
    <Confirm
      title={`Decline ${ask.request.name}'s request?`}
      body={`The invite stops working, and ${ask.request.name} is told at their next sync. Send a new invite if this was a mistake.`}
      action={`Decline ${ask.request.name}`}
      onClose={close}
      onConfirm={async () => {
        try {
          await commands.revokeInvite(ask.invite_id);
          resolve(ask.request.request_id);
          bumpMembers();
          return null;
        } catch (e) {
          return errText(e);
        }
      }}
    />
  );
}

/** Approve… (M3Invite 4b): who asks, every device and its fingerprint, the recovery key, the invite's access and what
 * saving re-encrypts. Approve sends the digest of exactly this bundle; a different one is refused. */
function Approve({ a, onClose }: Readonly<{ a: Asked; onClose: () => void }>) {
  const r = a.request;
  const [rules, setRules] = useState<AccessRuleDto[] | null>(null);
  const [plan, setPlan] = useState<{ secrets: number | null; why: string | null } | null>(null);
  useEffect(() => {
    let live = true;
    commands
      .listInvites(a.vault_id)
      .then((all) => {
        const got = granted(all.find((i) => i.id === a.invite_id)?.rules ?? []);
        if (live) setRules(got);
        return commands.previewAccess(a.vault_id, null, "member", got);
      })
      .then(
        (p) => live && setPlan({ secrets: p.secrets, why: null }),
        (e: unknown) => live && setPlan({ secrets: null, why: errText(e) }),
      );
    return () => {
      live = false;
    };
  }, [a.vault_id, a.invite_id]);
  return (
    <Confirm
      title={`Add ${r.name} to ${a.vault_name}?`}
      action={`Approve ${r.name}`}
      tone="primary"
      ready={rules !== null}
      onClose={onClose}
      body={
        <>
          <p>
            {r.name} asked to join from {r.devices.length === 1 ? "this device" : "these devices"}. Compare the
            fingerprint with {r.name} first.
          </p>
          <dl className="m-kv j-ask">
            {r.devices.map((d) => (
              <Device key={d.fingerprint} name={d.name} fp={d.fingerprint} />
            ))}
            <dt>Recovery key</dt>
            <dd className="mono">{r.recovery}</dd>
            <dt>Access</dt>
            <dd>
              {rules === null
                ? "…"
                : rules.length === 0
                  ? "No folders yet"
                  : rules.map((x) => (
                      <span key={x.area} className="j-rule">
                        <span className="mono">{x.area}</span>
                        <span className="v-chip">{LEVELS.find(([l]) => l === x.level)?.[1]}</span>
                      </span>
                    ))}
            </dd>
            {receivedNearby.has(r.request_id) && (
              <>
                <dt>Request</dt>
                <dd>
                  <ReceivedChip />
                </dd>
              </>
            )}
          </dl>
          {plan?.why && (
            <p role="alert" className="err small">
              {plan.why}
            </p>
          )}
          <PlanNote plan={plan} who={`${r.name}'s devices`} />
        </>
      }
      onConfirm={async () => {
        try {
          await commands.approveJoin(a.vault_id, a.invite_id, r.request_id, r.digest, true);
          resolve(r.request_id);
          bumpMembers();
          return null;
        } catch (e) {
          return errText(e);
        }
      }}
    />
  );
}

function Device({ name, fp }: Readonly<{ name: string; fp: string }>) {
  return (
    <>
      <dt>Device</dt>
      <dd>{name}</dd>
      <dt>Fingerprint</dt>
      <dd className="mono">{fp}</dd>
    </>
  );
}
