import * as Dialog from "@radix-ui/react-dialog";
import { useRef } from "react";
import type { HostKeyChoice, MismatchDetails } from "../../bindings";
import "./prompts.css";

export type HostKeyInfo = { hop: string; host: string; port: number; fingerprint: string; randomart: string };

export function HostKeyDialog({ info, onChoose }: { info: HostKeyInfo; onChoose: (c: HostKeyChoice) => void }) {
  const cancel = useRef<HTMLButtonElement>(null);
  return (
    <Dialog.Root open onOpenChange={(o) => !o && onChoose("Reject")}>
      <Dialog.Portal>
        <Dialog.Overlay className="dlg-overlay" />
        <Dialog.Content
          className="dlg"
          aria-label="Unknown host key"
          onOpenAutoFocus={(e) => {
            e.preventDefault();
            cancel.current?.focus();
          }}
          onInteractOutside={(e) => e.preventDefault()}
        >
          <Dialog.Title>First connection to {info.hop}</Dialog.Title>
          <Dialog.Description>
            Hopline hasn't seen this server before. Compare the fingerprint with one your admin gave you before trusting
            it.
          </Dialog.Description>
          <dl>
            <dt>Address</dt>
            <dd>
              {info.host}:{info.port}
            </dd>
            <dt>Fingerprint</dt>
            <dd className="fp">{info.fingerprint}</dd>
          </dl>
          <pre aria-label="Key randomart">{info.randomart}</pre>
          <div className="dlg-actions">
            <button ref={cancel} className="btn" onClick={() => onChoose("Reject")}>
              Cancel
            </button>
            <button className="btn" onClick={() => onChoose("AcceptOnce")}>
              Trust once
            </button>
            <button className="btn" onClick={() => onChoose("AcceptAndSave")}>
              Trust and save
            </button>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** Where the blocking pin lives and how to clear it once the change is confirmed legitimate. */
function ClearHint({ d }: { d: MismatchDetails }) {
  if (d.sources.includes("Revoked"))
    return (
      <p>
        The presented key is marked <code>@revoked</code> in <code>~/.ssh/known_hosts</code>. Hopline never connects
        with a revoked key.
      </p>
    );
  const name = d.port === 22 ? d.host : `[${d.host}]:${d.port}`;
  return (
    <>
      {d.sources.includes("Vault") && (
        <p>
          The old key is saved in Hopline. If the change is legitimate, delete it under Keychain › Known hosts, then
          reconnect.
        </p>
      )}
      {d.sources.includes("UserFile") && (
        <p>
          The old key is in <code>~/.ssh/known_hosts</code>. If the change is legitimate, remove it with{" "}
          <code>ssh-keygen -R "{name}"</code>, then reconnect.
        </p>
      )}
    </>
  );
}

/** Blocking panel for a changed host key. No trust button by design. */
export function MismatchPanel({ error }: { error: { message: string; details?: MismatchDetails | null } }) {
  const d = error.details;
  return (
    <section
      className="dlg mismatch"
      role="alert"
      aria-label="Host key changed"
      style={{ position: "static", transform: "none", margin: "auto" }}
    >
      <h2>Host key changed. Connection blocked.</h2>
      {d ? (
        <dl>
          <dt>Hop</dt>
          <dd>{d.hop}</dd>
          <dt>Address</dt>
          <dd>
            {d.host}:{d.port}
          </dd>
          <dt>Presented</dt>
          <dd>{d.presented}</dd>
          <dt>Expected</dt>
          <dd>
            {d.expected.map((e) => (
              <div key={e}>{e}</div>
            ))}
          </dd>
        </dl>
      ) : (
        // No structured details: show the message verbatim rather than hide detail.
        <p>{error.message}</p>
      )}
      <p>Someone may be intercepting this connection. Contact the server's administrator.</p>
      {d && <ClearHint d={d} />}
    </section>
  );
}
