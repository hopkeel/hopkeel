import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { PAIRING_EVENT, commands, type DeviceVaultDto, type PairingRequestDto } from "../../bindings";
import { isAppError } from "../../app/guards";
import { Icon } from "../../app/icons";
import { errText, useHosts } from "../../state/hosts";
import { Flyover } from "../hosts/common";
import { NearbyNotice, NearbySection, ReceivedChip, type NearbyCopy } from "../nearby/NearbySection";
import { useNearby } from "../nearby/useNearby";
import { andList } from "./DeviceDialogs";
import { VaultRows } from "./VaultRows";
import "../vaults/members/members.css";
import "./devices.css";

const COPY: NearbyCopy = {
  looking: "Looking on this network…",
  countdown: true,
  delivered: "A request arrived on this network",
};

type Done = { name: string; fingerprint: string; vaults: DeviceVaultDto[] };
const NOT_YET =
  "Not approved yet: your personal vault's change wasn't sent, so the new device keeps waiting. Approve again once it can sync.";
type Step =
  | { s: "code"; err?: string; gone?: string; none?: boolean }
  | { s: "found"; req: PairingRequestDto; more: number; err?: string; nearby?: boolean }
  | { s: "expired"; name: string }
  | { s: "done"; d: Done };

const isWithdrawn = (x: unknown): x is { type: "Withdrawn"; request_id: string } =>
  typeof x === "object" && x !== null && "request_id" in x && typeof x.request_id === "string";

/** Settings › Devices › Add device (M3Pairing, existing device): type the new device's code, compare its six words,
 * name, OS and key fingerprint, then Approve (bound to exactly the request shown) or Decline. Nothing goes through a
 * Hopkeel server: the request travels in the personal vault's git remote. */
export function AddDevice({ onClose }: Readonly<{ onClose: () => void }>) {
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [step, setStep] = useState<Step>({ s: "code" });
  const vaults = useHosts((s) => s.vaults).map((v) => v.name);
  const shownId = step.s === "found" ? step.req.request_id : null;
  // The code Find was pressed with: Nearby listens for it while no request is shown (M3-R21).
  const [sent, setSent] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const nearby = useNearby(sent && step.s === "code" ? { screen: "AddDevice", code: sent } : null, {
    // The same request found both ways is one card; nearby marks it received over the network.
    onPairing: (req) =>
      setStep((st) =>
        st.s !== "found"
          ? { s: "found", req, more: 0, nearby: true }
          : st.req.request_id === req.request_id
            ? { ...st, nearby: true }
            : st,
      ),
  });
  // Nothing on the remote yet: said only while nearby is off, else the Nearby section says what happens.
  const none =
    step.s === "code" && step.none && nearby.view.s === "off"
      ? "No device is waiting with this code. Check it on the new device's screen."
      : undefined;
  const err = step.s === "code" ? (step.err ?? none ?? step.gone) : undefined;
  // A request shown here that left the remote (expired, cancelled on the new device) closes its card.
  useEffect(() => {
    if (!shownId) return;
    const un = listen<unknown>(PAIRING_EVENT, ({ payload }) => {
      if (isWithdrawn(payload) && payload.request_id === shownId)
        setStep({ s: "code", gone: "That request is gone: it expired or was cancelled on the new device." });
    }).catch(() => null);
    return () => void un.then((f) => f?.());
  }, [shownId]);

  async function find(e: FormEvent) {
    e.preventDefault();
    if (busy || !code.trim()) return;
    setBusy(true);
    setSent(code);
    nearby.retry();
    try {
      const [req, ...rest] = await commands.findPairing(code);
      // A card nearby already showed stays (with its chip): a late find only adds how many more there are.
      setStep((st) =>
        st.s === "found"
          ? req && st.req.request_id === req.request_id
            ? { ...st, more: rest.length }
            : st
          : req
            ? { s: "found", req, more: rest.length }
            : { s: "code", none: true },
      );
    } catch (x) {
      setStep((st) => (st.s === "found" ? st : { s: "code", err: errText(x) }));
    } finally {
      setBusy(false);
    }
  }
  async function approve(req: PairingRequestDto) {
    setBusy(true);
    try {
      const r = await commands.approvePairing(req.request_id, req.digest, true);
      // The vaults have the device, but the new device only goes on once the approval reached the remote.
      if (!r.approved) setStep({ s: "found", req, more: 0, err: NOT_YET });
      else setStep({ s: "done", d: { name: req.name, fingerprint: req.fingerprint, vaults: r.vaults } });
    } catch (x) {
      if (isAppError(x) && x.kind === "Conflict" && /expired/.test(x.message))
        setStep({ s: "expired", name: req.name });
      else setStep({ s: "found", req, more: 0, err: errText(x) });
    } finally {
      setBusy(false);
    }
  }

  const footer =
    step.s === "found" ? (
      <>
        <button type="button" className="btn" onClick={onClose}>
          Decline
        </button>
        <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void approve(step.req)}>
          {busy ? "Approving…" : `Approve ${step.req.name}`}
        </button>
      </>
    ) : (
      <button type="button" className="btn" onClick={onClose}>
        {step.s === "done" ? "Close" : "Cancel"}
      </button>
    );
  return (
    <Flyover title="Add device" subtitle="Settings › Devices" onClose={onClose} footer={footer}>
      {step.s === "done" ? (
        <Added d={step.d} />
      ) : step.s === "expired" ? (
        <div className="v-note warn m-note" role="alert">
          <Icon name="alert" />
          <span className="dv-stack">
            <b>Code {code.trim().toUpperCase()} expired</b>
            <span>Ask for a new code on {step.name} and enter it again.</span>
          </span>
        </div>
      ) : (
        <>
          <p className="dim">
            Type the code from the new device. Nothing goes through a Hopkeel server: the request travels in your
            personal vault's git remote.
          </p>
          <NearbyNotice
            n={nearby}
            side="listen"
            onEnterCode={() => {
              input.current?.focus();
              input.current?.select();
            }}
          />
          <form className="dv-form" onSubmit={(e) => void find(e)}>
            <label>
              Code on the new device
              <span className="dv-code">
                <input
                  ref={input}
                  className="mono"
                  value={code}
                  autoFocus
                  autoComplete="off"
                  spellCheck={false}
                  aria-invalid={step.s === "code" && (step.err ?? none) ? true : undefined}
                  onChange={(e) => setCode(e.target.value)}
                />
                <button type="submit" className="btn btn-sm" disabled={busy || !code.trim()}>
                  {busy && step.s === "code" ? "Finding…" : "Find"}
                </button>
              </span>
            </label>
            {err && (
              <p role="alert" className="err small">
                {err}
              </p>
            )}
          </form>
          {step.s === "found" ? (
            <Found req={step.req} more={step.more} err={step.err} vaults={vaults} nearby={step.nearby} />
          ) : (
            <>
              <NearbySection n={nearby} copy={COPY} side="listen" />
              {nearby.view.s === "looking" && (
                <p className="v-note v-note-i m-note">
                  <Icon name="info" />
                  <span>If nothing is found, the request still arrives through your sync server.</span>
                </p>
              )}
            </>
          )}
        </>
      )}
    </Flyover>
  );
}

function Found({
  req,
  more,
  err,
  vaults,
  nearby,
}: Readonly<{ req: PairingRequestDto; more: number; err?: string; vaults: readonly string[]; nearby?: boolean }>) {
  return (
    <>
      <section className="sec-card" aria-label={`Found: ${req.name}`}>
        <div className="sec-head">
          <h3>Found: {req.name}</h3>
          {nearby ? <ReceivedChip /> : <span className="v-chip">{req.os}</span>}
        </div>
        <div className="sec-body">
          <span>Do these words match the new device's screen?</span>
          <span className="dv-words" aria-label="Words to compare">
            {req.words.join(" · ")}
          </span>
          <span className="mono small dim">{req.fingerprint}</span>
          {more > 0 && (
            <span className="dim small">
              {more} more {more === 1 ? "device is" : "devices are"} waiting with this code: approve only the one whose
              words match.
            </span>
          )}
        </div>
      </section>
      <p className="v-note v-note-i m-note">
        <Icon name="info" />
        <span>
          Approving adds {req.name} to {andList(vaults) || "your vaults"}, one signed change each, and re-encrypts your
          secrets to it.
        </span>
      </p>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
    </>
  );
}

/** After Approve: a row per vault; a vault that missed the device offers to add it. */
function Added({ d }: Readonly<{ d: Done }>) {
  const [rows, setRows] = useState(d.vaults);
  const ok = rows.filter((r) => !r.error).length;
  const retry = async (r: DeviceVaultDto) => {
    try {
      const id = (await commands.listDevices()).find((x) => x.fingerprint === d.fingerprint)?.id;
      if (!id) throw new Error(`${d.name} isn't in your personal vault yet`);
      const row = await commands.addMyDevice(r.vault_id, id);
      setRows((xs) => xs.map((x) => (x.vault_id === r.vault_id ? row : x)));
    } catch (e) {
      setRows((xs) => xs.map((x) => (x.vault_id === r.vault_id ? { ...x, error: errText(e) } : x)));
    }
  };
  return (
    <>
      <div className="v-note v-note-i m-note" role="status">
        <Icon name="check" />
        <span>
          <b>{d.name} added.</b> Sent to {ok} {ok === 1 ? "vault" : "vaults"}. It shows in your device list.
        </span>
      </div>
      <VaultRows rows={rows} added retry={{ label: (r) => `Add ${d.name} to ${r.name}`, run: retry }} />
    </>
  );
}
