import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { PAIRING_EVENT, commands, type DeviceVaultDto, type PairingRequestDto } from "../../bindings";
import { isAppError } from "../../app/guards";
import { errText, useHosts } from "../../state/hosts";
import { requestEditor } from "../../state/ui";
import { Flyover } from "../hosts/common";
import { NearbyNotice, NearbySection, ReceivedChip, type NearbyCopy } from "../nearby/NearbySection";
import { useNearby, useNearbySetting, type NearbyView } from "../nearby/useNearby";
import { andList } from "./DeviceDialogs";
import { SaveFile, Unreached } from "./AddDeviceRoutes";
import { VaultRows } from "./VaultRows";
import "../vaults/members/members.css";
import "./devices.css";
import { Callout } from "../../app/Callout";

const COPY: NearbyCopy = {
  looking: "Looking on this network…",
  countdown: true,
  delivered: "Approval sent over this network",
};

type Done = { name: string; fingerprint: string; vaults: DeviceVaultDto[] };
const NOT_YET =
  "Not approved yet: your personal vault's change wasn't sent, so the new device keeps waiting. Approve again once it can sync.";
/** `sending`: approved here with no repository; the approval and Personal's first copy wait for the new device to take
 * them over this network. `unreached`: they couldn't; `save`: the pairing file instead (`saved`: its name, once saved). */
type Step =
  | { s: "code"; err?: string; gone?: string; none?: boolean }
  | { s: "found"; req: PairingRequestDto; more: number; err?: string; nearby?: boolean }
  | { s: "sending"; req: PairingRequestDto; vaults: DeviceVaultDto[]; until: number }
  | { s: "unreached"; req: PairingRequestDto; vaults: DeviceVaultDto[]; until: number }
  | { s: "save"; req: PairingRequestDto; vaults: DeviceVaultDto[]; until: number; saved?: string }
  | { s: "expired"; name: string }
  | { s: "done"; d: Done; keep?: boolean };

/** A nearby session that ended without handing the approval over. */
const ENDED: ReadonlySet<NearbyView["s"]> = new Set(["off", "stopped", "blocked", "wrong", "expired"]);

const isWithdrawn = (x: unknown): x is { type: "Withdrawn"; request_id: string } =>
  typeof x === "object" && x !== null && "request_id" in x && typeof x.request_id === "string";

/** Settings › Devices › Add device (M3Pairing, existing device; SS-R5): type the new device's short code to find it on
 * this network, or paste its long code to find it in the personal vault's repository; compare its six words, name, OS
 * and key fingerprint, then Approve (bound to exactly the request shown) or Decline. With no repository the approval
 * and Personal's first copy go to the new device over this network, encrypted with the code, or in a pairing file.
 * Nothing goes through a Hopkeel server. */
export function AddDevice({ onClose }: Readonly<{ onClose: () => void }>) {
  const [code, setCode] = useState("");
  const [long, setLong] = useState(false);
  const [busy, setBusy] = useState(false);
  const [step, setStep] = useState<Step>({ s: "code" });
  const vaults = useHosts((s) => s.vaults).map((v) => v.name);
  const repo = useHosts((s) => s.vaults.find((v) => v.role === "owner")?.remote ?? null);
  const shownId = step.s === "found" ? step.req.request_id : null;
  // The short code Find was pressed with: Nearby listens for it until the approval is handed over (M3-R21).
  const [sent, setSent] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  // `keep`: approved through the repository, but the request came nearby: a new device with no repository takes its
  // approval over this session, so it stays open while the flyover does.
  const listening =
    step.s === "code" || step.s === "found" || step.s === "sending" || (step.s === "done" && step.keep === true);
  const setting = useNearbySetting();
  const nearby = useNearby(sent && listening ? { screen: "AddDevice", code: sent } : null, {
    // The same request found both ways is one card; nearby marks it received over the network.
    onPairing: (req) =>
      setStep((st) =>
        st.s === "code"
          ? { s: "found", req, more: 0, nearby: true }
          : st.s === "found" && st.req.request_id === req.request_id
            ? { ...st, nearby: true }
            : st,
      ),
    // The new device took its approval.
    onDelivered: () =>
      setStep((st) =>
        st.s === "sending"
          ? { s: "done", d: { name: st.req.name, fingerprint: st.req.fingerprint, vaults: st.vaults } }
          : st,
      ),
  });
  // Nothing on the remote yet with this long code.
  const none =
    step.s === "code" && step.none
      ? "No device is waiting with this long code. Copy it again on the new device."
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
    if (!long) {
      // The short code only ever unlocks the nearby channel (SS-R5).
      if (code.replace(/[\s-]/g, "").length !== 6)
        return setStep({ s: "code", err: "The code is 6 letters and digits, as the new device shows it." });
      if (setting === false)
        return setStep({
          s: "code",
          err: "Finding nearby devices is off on this computer, so the code finds nothing. Turn it on in Settings › Devices, or paste the new device's long code.",
        });
      setStep({ s: "code" });
      setSent(code);
      nearby.retry();
      return;
    }
    setBusy(true);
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
  async function approve(req: PairingRequestDto, viaNearby: boolean) {
    setBusy(true);
    try {
      const r = await commands.approvePairing(req.request_id, req.digest, true);
      // The vaults have the device, but the new device only goes on once its approval reached it: on the remote, or,
      // with no repository, over this network or in a pairing file.
      if (r.approved)
        setStep({
          s: "done",
          d: { name: req.name, fingerprint: req.fingerprint, vaults: r.vaults },
          keep: viaNearby && r.file_until !== null,
        });
      else if (r.file_until !== null && !repo)
        setStep({ s: viaNearby ? "sending" : "unreached", req, vaults: r.vaults, until: r.file_until });
      else setStep({ s: "found", req, more: 0, err: r.file_error ?? NOT_YET });
    } catch (x) {
      if (isAppError(x) && x.kind === "Conflict" && /expired/.test(x.message))
        setStep({ s: "expired", name: req.name });
      else setStep({ s: "found", req, more: 0, err: errText(x) });
    } finally {
      setBusy(false);
    }
  }

  // Waiting for the new device to take its approval, and the session ended first: the routes still open.
  const stuck = step.s === "unreached" || (step.s === "sending" && ENDED.has(nearby.view.s));
  const footer =
    step.s === "found" ? (
      <>
        <button type="button" className="btn" onClick={onClose}>
          Decline
        </button>
        <button
          type="button"
          className="btn btn-primary"
          disabled={busy}
          onClick={() => void approve(step.req, !!step.nearby)}
        >
          {busy ? "Approving…" : `Approve ${step.req.name}`}
        </button>
      </>
    ) : step.s === "save" && !step.saved ? (
      <button type="button" className="btn" onClick={() => setStep({ ...step, s: "unreached" })}>
        Cancel
      </button>
    ) : (
      <button type="button" className="btn" onClick={onClose}>
        {step.s === "done" || stuck || step.s === "save" ? "Close" : "Cancel"}
      </button>
    );
  let body;
  if (step.s === "done") body = <Added d={step.d} />;
  else if (step.s === "expired")
    body = (
      <Callout as="div" tone="warn" icon="alert" role="alert">
        <span className="dv-stack">
          <b>{long ? "This request expired" : `Code ${code.trim().toUpperCase()} expired`}</b>
          <span>Ask for a new code on {step.name} and enter it again.</span>
        </span>
      </Callout>
    );
  else if (step.s === "save")
    body = step.saved ? (
      <Callout as="div" icon="check" role="status">
        <span className="dv-stack">
          <b>Saved {step.saved}</b>
          <span>
            Carry it to {step.req.name} and open it there: Pair this device › Open pairing file. It works until it
            expires.
          </span>
        </span>
      </Callout>
    ) : (
      <SaveFile
        name={step.req.name}
        digest={step.req.digest}
        until={step.until}
        onSaved={(saved) => setStep({ ...step, saved })}
      />
    );
  else if (stuck && (step.s === "sending" || step.s === "unreached"))
    body = (
      <Unreached
        name={step.req.name}
        onRetry={() => {
          setStep({ ...step, s: "sending" });
          nearby.retry();
        }}
        onBackUp={() => {
          onClose();
          requestEditor({ kind: "remote" });
        }}
        onSave={() => setStep({ ...step, s: "save" })}
      />
    );
  else if (step.s === "sending")
    body = (
      <p role="status" className="dv-wait">
        Sending {step.req.name} its approval and a first copy of your personal vault over this network…
      </p>
    );
  else
    body = (
      <>
        <p className="dim">
          {long
            ? "Paste the long code the new device shows. The request travels in your personal vault's repository."
            : "Type the code from the new device. Nothing goes through a Hopkeel server."}
        </p>
        {!long && (
          <NearbyNotice
            n={nearby}
            side="listen"
            onEnterCode={() => {
              input.current?.focus();
              input.current?.select();
            }}
          />
        )}
        <form className="dv-form" onSubmit={(e) => void find(e)}>
          <label>
            {long ? "Long code from the new device" : "Code on the new device"}
            <span className="dv-code">
              <input
                ref={input}
                key={long ? "long" : "short"}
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
          {step.s === "code" && (
            <p className="dim small">
              {long
                ? "On the same network? "
                : "Pairing through your repository? Paste the new device's long code instead. "}
              <button
                type="button"
                className="link-btn"
                onClick={() => {
                  setLong(!long);
                  setCode("");
                  setStep({ s: "code" });
                }}
              >
                {long ? "Type the short code" : "Paste long code"}
              </button>
            </p>
          )}
        </form>
        {step.s === "found" ? (
          <Found req={step.req} more={step.more} err={step.err} vaults={vaults} nearby={step.nearby} noRepo={!repo} />
        ) : (
          !long && (
            <>
              <NearbySection n={nearby} copy={COPY} side="listen" />
              {nearby.view.s === "looking" && repo && (
                <Callout icon="info">
                  Not found? Paste the new device's long code to find it through your repository.
                </Callout>
              )}
            </>
          )
        )}
      </>
    );
  return (
    <Flyover title="Add device" subtitle="Settings › Devices" onClose={onClose} footer={footer}>
      {body}
    </Flyover>
  );
}

function Found({
  req,
  more,
  err,
  vaults,
  nearby,
  noRepo,
}: Readonly<{
  req: PairingRequestDto;
  more: number;
  err?: string;
  vaults: readonly string[];
  nearby?: boolean;
  noRepo: boolean;
}>) {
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
      <Callout icon="info">
        Approving adds {req.name} to {andList(vaults) || "your vaults"}, one signed change each, and re-encrypts your
        secrets to it.
      </Callout>
      {nearby && noRepo && (
        <Callout icon="info">
          Approving sends {req.name} a first copy of your personal vault over this network, encrypted with the code. No
          repository needed.
        </Callout>
      )}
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
      <Callout as="div" icon="check" role="status">
        <b>{d.name} added.</b> Sent to {ok} {ok === 1 ? "vault" : "vaults"}. It shows in your device list.
      </Callout>
      <VaultRows rows={rows} retry={{ label: (r) => `Add ${d.name} to ${r.name}`, run: retry }} />
    </>
  );
}
