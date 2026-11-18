import * as Dialog from "@radix-ui/react-dialog";
import { useRef } from "react";
import type { HostKeyChoice } from "../../bindings";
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
          onOpenAutoFocus={(e) => { e.preventDefault(); cancel.current?.focus(); }}
          onInteractOutside={(e) => e.preventDefault()}
        >
          <Dialog.Title>First connection to {info.hop}</Dialog.Title>
          <Dialog.Description>Hopline hasn't seen this server before. Compare the fingerprint with one your admin gave you before trusting it.</Dialog.Description>
          <dl>
            <dt>Address</dt><dd>{info.host}:{info.port}</dd>
            <dt>Fingerprint</dt><dd className="fp">{info.fingerprint}</dd>
          </dl>
          <pre aria-label="Key randomart">{info.randomart}</pre>
          <div className="dlg-actions">
            <button ref={cancel} className="btn" onClick={() => onChoose("Reject")}>Cancel</button>
            <button className="btn" onClick={() => onChoose("AcceptOnce")}>Trust once</button>
            <button className="btn btn-primary" onClick={() => onChoose("AcceptAndSave")}>Trust and save</button>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

const RE = /host key for (.+?):(\d+) \((.+?)\) has changed: presented (\S+), expected one of \[(.*)\]/s;

/** Blocking panel for a changed host key. No trust button by design. */
export function MismatchPanel({ message }: { message: string }) {
  const m = RE.exec(message);
  const expected = m ? [...m[5].matchAll(/"([^"]*)"/g)].map((x) => x[1]) : [];
  return (
    <section className="dlg mismatch" role="alert" aria-label="Host key changed" style={{ position: "static", transform: "none", margin: "auto" }}>
      <h2>Host key changed. Connection blocked.</h2>
      {m ? (
        <dl>
          <dt>Hop</dt><dd>{m[3]}</dd>
          <dt>Address</dt><dd>{m[1]}:{m[2]}</dd>
          <dt>Presented</dt><dd>{m[4]}</dd>
          <dt>Expected</dt><dd>{expected.map((e) => <div key={e}>{e}</div>)}</dd>
        </dl>
      ) : (
        // Message format not recognised: show it verbatim rather than hide detail.
        <p>{message}</p>
      )}
      <p>Someone may be intercepting this connection. Contact the server's administrator. If the change is legitimate, remove the old key from the known hosts first.</p>
    </section>
  );
}
