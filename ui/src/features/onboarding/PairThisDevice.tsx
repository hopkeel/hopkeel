import { useEffect, useRef, useState } from "react";
import { commands, type ListedVaultDto, type PairingFileRefusal, type PairingStartedDto } from "../../bindings";
import { isAppError } from "../../app/guards";
import { errText } from "../../state/hosts";
import { requestEditor } from "../../state/ui";
import { pickFile } from "../hosts/common";
import { ReceivedChip } from "../nearby/NearbySection";
import { useNearby } from "../nearby/useNearby";
import { PairCode } from "./PairCode";
import { PairForm, type PairStart } from "./PairForm";
import { NOTHING_TRUSTED, OpenedFile, RefusedFile, baseName } from "./PairByFile";
import "../settings/settings.css";
import "../vaults/vaults.css";
import "../unlock/unlock.css";
import "./pair.css";

const POLL_MS = 3000;
type Via = "repo" | "nearby" | "file";
type Done = { name: string; fingerprint: string; vaults: ListedVaultDto[]; via: Via };
type Step =
  | { s: "form"; err: string | null }
  | { s: "code"; err?: string }
  | { s: "file"; file: string; name: string; fingerprint: string; words: string[]; until: number; err?: string }
  | { s: "refused"; why: PairingFileRefusal; until: number | null }
  | { s: "check"; name: string; fingerprint: string; until: number; err?: string }
  | { s: "done"; d: Done }
  | { s: "expired"; err?: string };

/**
 * Pair this device (M3Pairing new device, M3Recovery 8, SS-R5/SS-R9), from the start screen: optionally sign in to the
 * personal vault's remote, show the short code (and its QR code) and the six words, wait for one of the person's devices
 * to approve, over this network or the repository, or open the pairing file it saved; then check who approved before
 * anything is trusted. Cancel or a mismatch go back to the start screen. The code's 10 minutes passing doesn't drop the
 * pairing: a pairing file saved in time still opens. This device never makes or shows a recovery key (it takes the
 * person's). The passphrase stays in this component only while the flow is open, so "Show a new code" can start again.
 */
export function PairThisDevice({
  link,
  onPaired,
  onExit,
}: Readonly<{
  link: { url: string; ca: string | null } | null;
  onPaired: () => void;
  onExit: (note: string | null) => void;
}>) {
  const [step, setStep] = useState<Step>({ s: "form", err: null });
  const [busy, setBusy] = useState(false);
  const [held, setHeld] = useState<PairStart | null>(null);
  const [started, setStarted] = useState<PairingStartedDto | null>(null);
  const [now, setNow] = useState(Date.now);
  // While the code shows, the request also goes to devices on this network (M3-R21); the reverse check says so.
  const [viaNearby, setViaNearby] = useState(false);
  // Before setup there is no setting: only the form's box (always on with no repository), for this pairing.
  const nearby = useNearby(
    step.s === "code" && held?.nearby ? { screen: "PairThisDevice", opted_in: true } : null,
    { onDelivered: () => setViaNearby(true) },
    true,
  );
  // A pairing still open when this goes (unmount, lock): its keys, request and clone go too.
  const open = useRef(false);
  useEffect(
    () => () => {
      if (open.current) void commands.cancelPairing().catch(() => {});
    },
    [],
  );

  // Waiting: ask every few seconds (an approval on the repository, or one that came nearby); the countdown ticks.
  const waiting = step.s === "code" && !busy;
  useEffect(() => {
    if (!waiting) return;
    let live = true;
    const tick = setInterval(() => setNow(Date.now()), 1000);
    const poll = setInterval(() => {
      commands.pairingStatus().then(
        (st) => {
          if (!live) return;
          if (st.state === "approved")
            setStep({ s: "check", name: st.name, fingerprint: st.fingerprint, until: st.until });
          else if (st.state === "expired") setStep({ s: "expired" });
        },
        () => {}, // offline for a moment: the next poll tries again
      );
    }, POLL_MS);
    return () => {
      live = false;
      clearInterval(tick);
      clearInterval(poll);
    };
  }, [waiting]);

  // Deadlines, ticked here so a screen never sits past its time. Waiting: the code's expiry shows "This code expired"
  // (the keys stay, for a pairing file). On a check: the approval's own `until`; once it passes, nothing more can be
  // trusted. While It matches is being confirmed, the confirm's result decides (it may have paired this device).
  const deadline =
    step.s === "code"
      ? (started?.expires ?? null)
      : (step.s === "check" || step.s === "file") && !busy
        ? step.until
        : null;
  const on = step.s;
  useEffect(() => {
    if (deadline === null) return;
    const t = setTimeout(
      () => {
        if (on === "code") return setStep({ s: "expired" });
        if (on === "file") return setStep({ s: "refused", why: "expired", until: deadline });
        open.current = false;
        void commands.cancelPairing().catch(() => {});
        setHeld(null);
        onExit(`This approval expired before it was confirmed. ${NOTHING_TRUSTED}`);
      },
      // setTimeout's longest delay; a later deadline fires early otherwise.
      Math.min(Math.max(0, deadline * 1000 - Date.now()), 2 ** 31 - 1),
    );
    return () => clearTimeout(t);
  }, [deadline, on, onExit]);

  async function begin(s: PairStart) {
    setHeld(s);
    setBusy(true);
    try {
      const st = await commands.startPairing(s.passphrase, s.deviceName, s.form);
      open.current = true;
      setNow(Date.now());
      setStarted(st);
      setViaNearby(false);
      setStep({ s: "code" });
    } catch (e) {
      setStep({ s: "form", err: errText(e) });
    } finally {
      setBusy(false);
    }
  }
  async function cancel(note: string | null) {
    open.current = false;
    setHeld(null);
    await commands.cancelPairing().catch(() => {});
    onExit(note);
  }
  /** Back from a pairing file: the code's screen while it lasts, else its expired one. */
  const back = () => setStep(started && started.expires * 1000 > Date.now() ? { s: "code" } : { s: "expired" });
  async function openFile() {
    const from = step.s === "expired" ? "expired" : "code";
    const path = await pickFile("Open pairing file").catch(() => null);
    if (!path) return;
    setBusy(true);
    try {
      const r = await commands.openPairingFile(path);
      if (r.state === "refused") setStep({ s: "refused", why: r.why, until: r.until });
      else setStep({ s: "file", file: baseName(path), ...r });
    } catch (e) {
      setStep({ s: from, err: errText(e) });
    } finally {
      setBusy(false);
    }
  }
  async function matches(fingerprint: string, name: string, via: Via) {
    setBusy(true);
    try {
      const vaults = await commands.confirmPairing(fingerprint, true);
      open.current = false;
      setStep({ s: "done", d: { name, fingerprint, vaults, via } });
    } catch (e) {
      // The approval didn't verify: stop, nothing is trusted. Anything else (the remote unreachable a moment) keeps
      // the pairing: the other device already added this one, so It matches can be pressed again.
      if (isAppError(e) && e.kind === "PinMismatch") await cancel(`Pairing stopped: ${e.message}. ${NOTHING_TRUSTED}`);
      else setStep((st) => (st.s === "check" || st.s === "file" ? { ...st, err: errText(e) } : st));
    } finally {
      setBusy(false);
    }
  }

  let body;
  if (step.s === "form")
    body = (
      <PairForm
        link={link}
        busy={busy}
        err={step.err}
        onStart={(s) => void begin(s)}
        onBack={() => void cancel(null)}
      />
    );
  else if (step.s === "code" && started)
    body = (
      <>
        <PairCode
          started={started}
          repo={held?.form?.url ?? null}
          now={now}
          nearby={nearby}
          busy={busy}
          onOpenFile={() => void openFile()}
          onCancel={() => void cancel(null)}
        />
        {step.err && (
          <p role="alert" className="err">
            {step.err}
          </p>
        )}
      </>
    );
  else if (step.s === "file")
    body = (
      <OpenedFile
        {...step}
        busy={busy}
        onCancel={back}
        onMatch={() => void matches(step.fingerprint, step.name, "file")}
      />
    );
  else if (step.s === "refused")
    body = <RefusedFile why={step.why} until={step.until} onBack={back} onNewCode={() => held && void begin(held)} />;
  else if (step.s === "check")
    body = (
      <Check
        {...step}
        viaNearby={viaNearby}
        busy={busy}
        onNo={() => void cancel(`It didn't match, so pairing stopped. ${NOTHING_TRUSTED}`)}
        onYes={() => void matches(step.fingerprint, step.name, viaNearby ? "nearby" : "repo")}
      />
    );
  else if (step.s === "done")
    body = <Paired d={step.d} me={held?.deviceName ?? "this computer"} backedUp={!!held?.form} onPaired={onPaired} />;
  else
    body = (
      <section className="card pair-card" aria-labelledby="pair-exp-h">
        <h1 id="pair-exp-h">This code expired</h1>
        <p role="alert">Codes last 10 minutes. Nothing was approved.</p>
        <p>A pairing file your other device saved in time still opens here.</p>
        {step.s === "expired" && step.err && (
          <p role="alert" className="err">
            {step.err}
          </p>
        )}
        <div className="row">
          <button
            className="btn btn-primary"
            type="button"
            disabled={busy || !held}
            onClick={() => held && void begin(held)}
          >
            Show a new code
          </button>
          <button className="btn" type="button" disabled={busy} onClick={() => void openFile()}>
            Open pairing file…
          </button>
          <button className="btn" type="button" onClick={() => void cancel(null)}>
            Back
          </button>
        </div>
      </section>
    );
  return <main className="gate">{body}</main>;
}

/** The reverse check (M3Pairing): who approved, to compare with that device's Settings › Devices. */
function Check({
  name,
  fingerprint,
  err,
  viaNearby,
  busy,
  onNo,
  onYes,
}: Readonly<{
  name: string;
  fingerprint: string;
  err?: string;
  viaNearby: boolean;
  busy: boolean;
  onNo: () => void;
  onYes: () => void;
}>) {
  return (
    <section className="card pair-card" aria-labelledby="pair-check-h">
      <h1 id="pair-check-h">Check who approved this computer</h1>
      <dl className="pair-who">
        <dt>Approved by</dt>
        <dd>{name}</dd>
        <dt>Fingerprint</dt>
        <dd className="mono">{fingerprint}</dd>
        {viaNearby && (
          <>
            <dt>Request</dt>
            <dd>
              <ReceivedChip />
            </dd>
          </>
        )}
      </dl>
      <p>Check this matches Settings › Devices on {name}.</p>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className="row pair-end">
        <button className="btn btn-danger" type="button" disabled={busy} onClick={onNo}>
          It doesn't match
        </button>
        <button className="btn btn-primary" type="button" disabled={busy} onClick={onYes}>
          It matches
        </button>
      </div>
    </section>
  );
}

const CAME: Record<Via, (name: string) => string> = {
  repo: () => "Your personal vault syncs to this computer. Hosts appear as it unlocks.",
  nearby: (n) => `Your personal vault came over your network from ${n}. Hosts appear as it unlocks.`,
  file: (n) => `Your personal vault came in a pairing file from ${n}. Hosts appear as it unlocks.`,
};

/** Paired (board PairNearby 3): how Personal came, who approved, and, with no repository, that it isn't backed up. */
function Paired({
  d,
  me,
  backedUp,
  onPaired,
}: Readonly<{ d: Done; me: string; backedUp: boolean; onPaired: () => void }>) {
  return (
    <section className="card pair-card" aria-labelledby="pair-done-h">
      <h1 id="pair-done-h">Paired with {d.name}</h1>
      <p role="status">{CAME[d.via](d.name)}</p>
      <dl className="pair-who">
        <dt>Approved by</dt>
        <dd>{d.name}</dd>
        <dt>Fingerprint</dt>
        <dd className="mono">{d.fingerprint}</dd>
      </dl>
      {!backedUp && (
        <div className="pair-note" role="note">
          <b>Not backed up</b>
          <span>
            Personal has no repository, so {d.name} and {me} each keep their own copy. A change on one doesn't reach the
            other.
          </span>
          <span>
            <button
              className="btn btn-sm"
              type="button"
              onClick={() => {
                onPaired();
                requestEditor({ kind: "remote" });
              }}
            >
              Back up to a repository…
            </button>
          </span>
        </div>
      )}
      {d.vaults.length > 0 && (
        <p>Team vaults to sign in to (Settings › Vaults): {d.vaults.map((v) => v.name).join(", ")}.</p>
      )}
      <button className="btn btn-primary" type="button" autoFocus onClick={onPaired}>
        Continue
      </button>
    </section>
  );
}
