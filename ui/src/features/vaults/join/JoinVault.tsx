import { useEffect, useState } from "react";
import { commands, type BundleDeviceDto, type InviteSummaryDto } from "../../../bindings";
import { isAppError } from "../../../app/guards";
import { Icon } from "../../../app/icons";
import { errText, useHosts } from "../../../state/hosts";
import { requestEditor, showEditor, useUi } from "../../../state/ui";
import { BlockedHint, Flyover, SecCard } from "../../hosts/common";
import { NearbyNotice, NearbySection, type NearbyCopy } from "../../nearby/NearbySection";
import { useNearby } from "../../nearby/useNearby";
import { SignIn, effectiveChoice, signInGap, toAuth, type SignInValue } from "../SignIn";
import { openVault } from "../store";
import "../members/members.css";
import "./join.css";

/** Invite text a link handed over, for the next Join flyover. Module memory only (never a store or storage): the
 * flyover reads it once on mount and it is cleared then. It carries the invite code. */
let prefill: string | null = null;
/** The joined vault whose state the flyover follows (waiting, declined), from a link or the Vault tab. */
let follow: string | null = null;

/** Drops a link's invite text not yet taken (locked, or the discard prompt kept the other editor). */
export function dropJoinPrefill() {
  prefill = null;
  follow = null;
}
/** Whether a link's invite text still waits (tests). */
export const peekJoinPrefill = () => prefill;

/** Opens Join team vault: empty, prefilled with invite text (a `hopkeel://join` link), or showing the state of a join
 * already sent (`vaultId`). */
export function openJoin(o: { text?: string; vaultId?: string } = {}) {
  prefill = o.text ?? null;
  follow = o.vaultId ?? null;
  // Already open (a second link, or Show join): remount it so it takes the new text or vault.
  if (useUi.getState().editor?.kind === "join") showEditor({ kind: "join" });
  else requestEditor({ kind: "join" });
}

const PAUSE_MS = 250;
const NEARBY: NearbyCopy = {
  looking: "Looking for the admin's computer on this network…",
  note: "You can also wait for the request to sync.",
  ready: "Sending your request…",
  delivered: "Your request reached the admin's computer",
};
type Stop = { invite: string };

/** Hosts › New… › Join team vault… (M3Invite 3a, 3b, 3c): paste the invite, check it, sign in, Join. Then the vault
 * waits for an admin's approval (it survives a restart: the vault summary's `joining`), is declined, or the join
 * stops because the vault's admin key is not the one the invite names. */
export function JoinVault({ onClose }: Readonly<{ onClose: () => void }>) {
  const [text, setText] = useState(() => prefill ?? "");
  const [joined, setJoined] = useState<string | null>(() => follow);
  useEffect(() => {
    prefill = null;
    follow = null;
  }, []);
  const [read, setRead] = useState<{ text: string; ok: InviteSummaryDto | null; why: string | null } | null>(null);
  const [signin, setSignin] = useState<SignInValue>({ choice: "agent", identity: "", token: "" });
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [stop, setStop] = useState<Stop | null>(null);
  const refresh = useHosts((s) => s.refresh);

  // The pasted text, checked by Rust's invite parser after a pause; never parsed here.
  useEffect(() => {
    const t = text.trim();
    if (!t) return;
    let live = true;
    const h = setTimeout(() => {
      commands.readInvite(t).then(
        (ok) => live && setRead({ text: t, ok, why: null }),
        (e: unknown) => live && setRead({ text: t, ok: null, why: errText(e) }),
      );
    }, PAUSE_MS);
    return () => {
      live = false;
      clearTimeout(h);
    };
  }, [text]);

  if (stop) return <Stopped stop={stop} onClose={onClose} />;
  if (joined) return <Joining vaultId={joined} onClose={onClose} />;

  const cur = read?.text === text.trim() ? read : null;
  const sum = cur?.ok ?? null;
  const url = sum?.url ?? "";
  const gap = !text.trim()
    ? "Paste the invite first"
    : !sum
      ? (cur?.why ?? "Checking the invite…")
      : signInGap(url, signin);

  async function join() {
    if (gap || busy || !sum) return;
    setBusy(true);
    setErr(null);
    const { auth, token } = toAuth(url, signin);
    try {
      const v = await commands.joinVault(text.trim(), auth, token);
      await refresh();
      setText("");
      setJoined(v.id);
    } catch (e) {
      if (isAppError(e) && e.kind === "PinMismatch") setStop({ invite: sum.admin });
      else setErr(errText(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Flyover
      title="Join team vault"
      subtitle="from an invite"
      onClose={onClose}
      footer={
        <>
          <BlockedHint reason={sum || !text.trim() ? gap : null} />
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy || !!gap}
            title={gap ?? undefined}
            onClick={() => void join()}
          >
            {busy ? "Joining…" : "Join"}
          </button>
        </>
      }
    >
      {err && (
        <p role="alert" className="banner v-fail">
          <b>Couldn't join: {err}.</b> Check your sign-in and that the admin gave you access on the sync server, then
          try again. Nothing was saved.
        </p>
      )}
      <p className="dim">Paste the invite you were sent, or open its link.</p>
      <label className="j-field">
        Invite
        <textarea
          className="mono j-text"
          rows={4}
          spellCheck={false}
          autoComplete="off"
          value={text}
          aria-invalid={cur?.why ? true : undefined}
          aria-describedby={cur?.why ? "join-why" : undefined}
          onChange={(e) => setText(e.target.value)}
        />
      </label>
      {cur?.why && (
        <p id="join-why" role="alert" className="err small">
          This isn't an invite Hopkeel can use: {cur.why}
        </p>
      )}
      {sum && (
        <section className="sec-card" aria-labelledby="join-inv">
          <div className="sec-head">
            <h3 id="join-inv">This invite</h3>
            <span className="v-chip j-valid">
              <Icon name="check" />
              Valid
            </span>
          </div>
          <dl className="m-kv j-kv">
            <dt>Sync address</dt>
            <dd className="mono">{sum.url}</dd>
            <dt>Admin key</dt>
            <dd className="mono">{sum.admin}</dd>
          </dl>
        </section>
      )}
      {sum && (
        <SecCard title="Sign in to the remote">
          <SignIn url={url} value={{ ...signin, choice: effectiveChoice(url, signin.choice) }} onChange={setSignin} />
        </SecCard>
      )}
      <p className="v-note m-note">
        <Icon name="info" />
        <span>
          An admin approves you before you can read anything. Hopkeel tells you if the vault's admin key doesn't match
          this invite.
        </span>
      </p>
    </Flyover>
  );
}

/** 3c: the vault was not signed by the admin the invite names. Nothing was saved; the only way on is Close. */
function Stopped({ stop, onClose }: Readonly<{ stop: Stop; onClose: () => void }>) {
  return (
    <Flyover
      title="Join team vault"
      subtitle="stopped"
      onClose={onClose}
      footer={
        <button type="button" className="btn" onClick={onClose}>
          Close
        </button>
      }
    >
      <div role="alert" className="v-note warn m-note j-stop">
        <Icon name="alert" />
        <span>
          <b>Stopped</b>
          <br />
          The vault's admin key doesn't match your invite. Don't continue: ask the admin who sent it.
        </span>
      </div>
      <section className="sec-card" aria-labelledby="join-key">
        <div className="sec-head">
          <h3 id="join-key">Admin key</h3>
        </div>
        <dl className="m-kv j-kv">
          <dt>Your invite</dt>
          <dd className="mono">{stop.invite}</dd>
          <dt>The vault</dt>
          <dd className="err">Signed by a different key</dd>
        </dl>
      </section>
      <p className="dim">Nothing was saved and you were not added.</p>
    </Flyover>
  );
}

/** 3b: the request is sent; the vault waits for an admin (or was declined, or is in). Follows the vault summary, so a
 * round's Approved or Declined shows here as it happens. */
function Joining({ vaultId, onClose }: Readonly<{ vaultId: string; onClose: () => void }>) {
  const v = useHosts((s) => s.vaults.find((x) => x.id === vaultId));
  const [me, setMe] = useState<BundleDeviceDto | null>(null);
  useEffect(() => {
    let live = true;
    commands.myKeys().then(
      (b) => live && setMe(b.devices[0] ?? null),
      () => {},
    );
    return () => {
      live = false;
    };
  }, []);
  const name = v?.name ?? "The vault";
  const status = !v ? "gone" : (v.joining ?? "in");
  // Waiting: the request also goes to the admin's computer if it is on this network (M3-R21).
  const nearby = useNearby(status === "waiting" ? { screen: "Join", vault_id: vaultId } : null);
  return (
    <Flyover
      title="Join team vault"
      subtitle={v?.name}
      onClose={onClose}
      footer={
        <>
          {status === "in" && (
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => {
                onClose();
                openVault(vaultId);
              }}
            >
              Open {name}
            </button>
          )}
          <button type="button" className="btn" onClick={onClose}>
            Close
          </button>
        </>
      }
    >
      <JoinSteps status={status} me={me} />
      <NearbyNotice n={nearby} side="look" />
      <NearbySection n={nearby} copy={NEARBY} side="look" />
      <p className="v-note m-note" role="status">
        <Icon name={status === "declined" ? "alert" : "info"} />
        <span>
          {status === "waiting"
            ? `Nothing is readable yet. ${name} shows in Hosts once an admin approves.`
            : status === "declined"
              ? `Your request to join ${name} was declined, or its invite was revoked or ran out. Ask the admin for a new invite.`
              : status === "in"
                ? `You're a member of ${name}. Its hosts are in Hosts.`
                : "This vault is no longer on this computer."}
        </span>
      </p>
    </Flyover>
  );
}

/** The joining steps: checked and sent are done; the last one waits, failed (declined) or is done (in). */
export function JoinSteps({ status, me }: Readonly<{ status: string; me: BundleDeviceDto | null }>) {
  const last = status === "waiting" ? "Current" : status === "declined" ? "Failed" : "Done";
  const steps: [string, string, string][] = [
    ["Done", "Invite checked", "The vault's admin key matches the invite."],
    ["Done", "Request sent", me ? `Asked as ${me.name} · ${me.fingerprint}` : "Asked with this device's keys."],
    [
      last,
      status === "waiting" ? "Waiting for an admin to approve…" : status === "declined" ? "Not approved" : "Approved",
      status === "waiting" ? "You can close this; Hopkeel finishes joining on its own." : "",
    ],
  ];
  return (
    <section className="sec-card" aria-labelledby="join-steps">
      <div className="sec-head">
        <h3 id="join-steps">Joining</h3>
      </div>
      <ol className="v-steps j-steps">
        {steps.map(([state, label, detail]) => (
          <li key={label} data-state={state}>
            <span className="v-mark" aria-hidden="true" />
            <div>
              <div className="v-st">
                {label}
                <span className="v-sronly"> ({state === "Current" ? "in progress" : state.toLowerCase()})</span>
              </div>
              {detail && <div className="dim small">{detail}</div>}
            </div>
          </li>
        ))}
      </ol>
    </section>
  );
}
