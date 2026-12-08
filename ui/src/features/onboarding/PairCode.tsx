import { useState } from "react";
import type { PairingStartedDto } from "../../bindings";
import { copyText } from "../../app/clipboard";
import { ScanCode } from "../settings/TwoStepSetupPanel";
import { NearbyOffer } from "../nearby/NearbyOffer";
import type { Nearby } from "../nearby/useNearby";

const left = (expires: number, now: number) => {
  const s = Math.max(0, expires - Math.floor(now / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

/** Pair this device's code screen (board PairNearby 1): the short code nearby and its words, then the routes for a
 * device that isn't on this network: the long code for the repository (only with one), and a pairing file. */
export function PairCode({
  started,
  repo,
  now,
  nearby,
  busy,
  onOpenFile,
  onCancel,
}: Readonly<{
  started: PairingStartedDto;
  repo: string | null;
  now: number;
  nearby: Nearby;
  busy: boolean;
  onOpenFile: () => void;
  onCancel: () => void;
}>) {
  const [copied, setCopied] = useState<string | null>(null);
  const long = started.long_code;
  return (
    <section className="card pair-card" aria-labelledby="pair-code-h">
      <h1 id="pair-code-h">Add this computer to your Hopkeel</h1>
      {repo && (
        <p>
          Personal vault repository reached: <span className="mono">{repo}</span>
        </p>
      )}
      <div className="pair-code">
        <ScanCode width={started.qr_width} dark={started.qr_dark} label={`Pairing code ${started.code}`} />
        <div className="pair-code-t">
          <span className="dim small">On one of your devices: Settings › Devices › Add device</span>
          <span className="pair-big mono" aria-label="Pairing code">
            {started.code}
          </span>
          <span className="dim small">Expires in {left(started.expires, now)}</span>
          <span className="dim small">Words to compare</span>
          <span className="mono" aria-label="Words to compare">
            {started.words.join(" · ")}
          </span>
        </div>
      </div>
      <NearbyOffer n={nearby} />
      <section className="pair-routes" aria-labelledby="pair-routes-h">
        <h2 id="pair-routes-h">Not on the same network?</h2>
        {long && (
          <div className="pair-route">
            <b>Through your repository</b>
            <span className="dim small">
              Copy this long code and paste it on your other device. It's too long to type.
            </span>
            <span className="pair-long">
              <span className="mono" aria-label="Long code">
                {long}
              </span>
              <button
                className="btn btn-sm"
                type="button"
                onClick={() =>
                  void copyText(long).then(
                    () => setCopied("Copied."),
                    () => setCopied("Couldn't copy: select the code and copy it."),
                  )
                }
              >
                Copy
              </button>
            </span>
            {copied && (
              <span role="status" className="dim small">
                {copied}
              </span>
            )}
          </div>
        )}
        <div className="pair-route">
          <b>Pairing file</b>
          <span className="dim small">Your other device saves a file for this computer. Open it here.</span>
          <span>
            <button className="btn btn-sm" type="button" disabled={busy} onClick={onOpenFile}>
              Open pairing file…
            </button>
          </span>
        </div>
      </section>
      <p role="status" className="pair-wait">
        <span className="pair-ring" aria-hidden="true" />
        Waiting for approval…
      </p>
      <div className="row pair-center">
        <button className="btn" type="button" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </section>
  );
}
