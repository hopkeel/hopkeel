import { useEffect, useRef, useState } from "react";
import { commands, type ListedVaultDto, type PairingStartedDto } from "../../bindings";
import { isAppError } from "../../app/guards";
import { errText } from "../../state/hosts";
import { ScanCode } from "../settings/TwoStepSetupPanel";
import { NearbyOffer } from "../nearby/NearbyOffer";
import { ReceivedChip } from "../nearby/NearbySection";
import { useNearby } from "../nearby/useNearby";
import { PairForm, type PairStart } from "./PairForm";
import "../settings/settings.css";
import "../vaults/vaults.css";
import "../unlock/unlock.css";
import "./pair.css";

const POLL_MS = 3000;
type Step =
  | { s: "form"; err: string | null }
  | { s: "code"; started: PairingStartedDto }
  | { s: "check"; name: string; fingerprint: string; err?: string }
  | { s: "done"; name: string; vaults: ListedVaultDto[] }
  | { s: "expired" };

const left = (expires: number, now: number) => {
  const s = Math.max(0, expires - Math.floor(now / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

/**
 * Pair this device (M3Pairing new device, M3Recovery 8), from the start screen: sign in to the personal vault's remote,
 * show the code (and its QR code) and the six words, wait for one of the person's devices to approve, then check who
 * approved before anything is trusted. Cancel, a mismatch or expiry go back to the start screen; this device never
 * makes or shows a recovery key (it takes the person's). The passphrase stays in this component only while the flow
 * is open, so "Show a new code" can start again.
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
  const [now, setNow] = useState(Date.now);
  // When the code expires (Unix seconds): checked here too, so the countdown never sits at 0:00.
  const [expires, setExpires] = useState(0);
  // While the code shows, the request also goes to devices on this network (M3-R21); the reverse check says so.
  const [viaNearby, setViaNearby] = useState(false);
  // Before setup there is no setting: only the form's box, for this pairing.
  const nearby = useNearby(
    step.s === "code" && held?.nearby ? { screen: "PairThisDevice", opted_in: true } : null,
    { onDelivered: () => setViaNearby(true) },
    true,
  );
  // A pairing still open when this goes (unmount, lock): its request and clone go too.
  const open = useRef(false);
  useEffect(
    () => () => {
      if (open.current) void commands.cancelPairing().catch(() => {});
    },
    [],
  );

  // Waiting: ask the remote every few seconds; the countdown ticks each second.
  const waiting = step.s === "code";
  useEffect(() => {
    if (!waiting) return;
    let live = true;
    const tick = setInterval(() => setNow(Date.now()), 1000);
    const poll = setInterval(() => {
      commands.pairingStatus().then(
        (st) => {
          if (!live) return;
          if (st.state === "approved") setStep({ s: "check", name: st.name, fingerprint: st.fingerprint });
          else if (st.state === "expired") {
            open.current = false;
            setStep({ s: "expired" });
          }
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

  // Expiry, ticked here: waiting, it shows "This code expired"; on the reverse check, back to the start screen.
  // While It matches is being confirmed, the confirm's result decides (it may have paired this device).
  const deadline = step.s === "code" || (step.s === "check" && !busy) ? expires : null;
  const onCheck = step.s === "check";
  useEffect(() => {
    if (deadline === null) return;
    const t = setTimeout(
      () => {
        open.current = false;
        void commands.cancelPairing().catch(() => {});
        if (onCheck) {
          setHeld(null);
          onExit("This code expired before it was confirmed. Nothing was trusted on this computer.");
        } else setStep({ s: "expired" });
      },
      // setTimeout's longest delay; a later deadline fires early otherwise.
      Math.min(Math.max(0, deadline * 1000 - Date.now()), 2 ** 31 - 1),
    );
    return () => clearTimeout(t);
  }, [deadline, onCheck, onExit]);

  async function begin(s: PairStart) {
    setHeld(s);
    setBusy(true);
    try {
      const started = await commands.startPairing(s.passphrase, s.deviceName, s.form);
      open.current = true;
      setNow(Date.now());
      setExpires(started.expires);
      setViaNearby(false);
      setStep({ s: "code", started });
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
  async function matches(fingerprint: string, name: string) {
    setBusy(true);
    try {
      const vaults = await commands.confirmPairing(fingerprint, true);
      open.current = false;
      setHeld(null);
      setStep({ s: "done", name, vaults });
    } catch (e) {
      // The approval didn't verify: stop, nothing is trusted. Anything else (the remote unreachable a moment) keeps
      // the pairing: the other device already added this one, so It matches can be pressed again.
      if (isAppError(e) && e.kind === "PinMismatch")
        await cancel(`Pairing stopped: ${e.message}. Nothing was trusted on this computer.`);
      else setStep({ s: "check", name, fingerprint, err: errText(e) });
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
  else if (step.s === "code") {
    const st = step.started;
    body = (
      <section className="card pair-card" aria-labelledby="pair-code-h">
        <h1 id="pair-code-h">Add this computer to your Hopkeel</h1>
        <p>
          Personal vault repository reached: <span className="mono">{held?.form.url}</span>
        </p>
        <div className="pair-code">
          <ScanCode width={st.qr_width} dark={st.qr_dark} label={`Pairing code ${st.code}`} />
          <div className="pair-code-t">
            <span className="dim small">On one of your devices: Settings › Devices › Add device</span>
            <span className="pair-big mono" aria-label="Pairing code">
              {st.code}
            </span>
            <span className="dim small">Expires in {left(st.expires, now)}</span>
            <span className="dim small">Words to compare</span>
            <span className="mono" aria-label="Words to compare">
              {st.words.join(" · ")}
            </span>
          </div>
        </div>
        <NearbyOffer n={nearby} />
        <p role="status" className="pair-wait">
          <span className="pair-ring" aria-hidden="true" />
          Waiting for approval…
        </p>
        <div className="row pair-center">
          <button className="btn" type="button" onClick={() => void cancel(null)}>
            Cancel
          </button>
        </div>
      </section>
    );
  } else if (step.s === "check")
    body = (
      <section className="card pair-card" aria-labelledby="pair-check-h">
        <h1 id="pair-check-h">Check who approved this computer</h1>
        <dl className="pair-who">
          <dt>Approved by</dt>
          <dd>{step.name}</dd>
          <dt>Fingerprint</dt>
          <dd className="mono">{step.fingerprint}</dd>
          {viaNearby && (
            <>
              <dt>Request</dt>
              <dd>
                <ReceivedChip />
              </dd>
            </>
          )}
        </dl>
        <p>Check this matches Settings › Devices on {step.name}.</p>
        {step.err && (
          <p role="alert" className="err">
            {step.err}
          </p>
        )}
        <div className="row pair-end">
          <button
            className="btn btn-danger"
            type="button"
            disabled={busy}
            onClick={() => void cancel("It didn't match, so pairing stopped. Nothing was trusted on this computer.")}
          >
            It doesn't match
          </button>
          <button
            className="btn btn-primary"
            type="button"
            disabled={busy}
            onClick={() => void matches(step.fingerprint, step.name)}
          >
            It matches
          </button>
        </div>
      </section>
    );
  else if (step.s === "done")
    body = (
      <section className="card pair-card" aria-labelledby="pair-done-h">
        <h1 id="pair-done-h">Paired with {step.name}</h1>
        <p role="status">Your personal vault syncs to this computer. Hosts appear as it unlocks.</p>
        {step.vaults.length > 0 && (
          <p>Team vaults to sign in to (Settings › Vaults): {step.vaults.map((v) => v.name).join(", ")}.</p>
        )}
        <button className="btn btn-primary" type="button" autoFocus onClick={onPaired}>
          Continue
        </button>
      </section>
    );
  else
    body = (
      <section className="card pair-card" aria-labelledby="pair-exp-h">
        <h1 id="pair-exp-h">This code expired</h1>
        <p role="alert">Codes last 10 minutes. Nothing was approved.</p>
        <div className="row">
          <button
            className="btn btn-primary"
            type="button"
            disabled={busy || !held}
            onClick={() => held && void begin(held)}
          >
            Show a new code
          </button>
          <button className="btn" type="button" onClick={() => void cancel(null)}>
            Back
          </button>
        </div>
      </section>
    );
  return <main className="gate">{body}</main>;
}
