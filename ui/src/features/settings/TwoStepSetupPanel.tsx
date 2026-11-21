import { useRef, useState, type FormEvent } from "react";
import { copyText } from "../../app/clipboard";
import { isAppError } from "../../app/guards";
import { commands, type TwoStepSetup } from "../../bindings";
import { CODE_LEN, CodeBoxes } from "../unlock/CodeBoxes";

const QUIET = 4; // modules of light margin: the QR minimum (the board shows 2), so phones find the code

/** The scan code, drawn from the backend's module matrix: one rect per dark module. */
export function ScanCode({
  width,
  dark,
  label = "Setup code to scan with an authenticator app",
}: {
  readonly width: number;
  readonly dark: readonly boolean[];
  readonly label?: string;
}) {
  const size = width + QUIET * 2;
  return (
    <svg
      className="ts-qr"
      width="160"
      height="160"
      viewBox={`${-QUIET} ${-QUIET} ${size} ${size}`}
      role="img"
      aria-label={label}
      shapeRendering="crispEdges"
    >
      <g fill="#0b0d10">
        {dark.map((d, i) => (d ? <rect key={i} x={i % width} y={Math.floor(i / width)} width="1" height="1" /> : null))}
      </g>
    </svg>
  );
}

/**
 * Turning two-step unlock on: scan or type the key, then confirm with a code. Only a correct code writes anything; the
 * key lives in this component and the backend's memory until then. `onDone` closes the panel (the backend has dropped
 * the key, or written it when `on`).
 */
export function TwoStepSetupPanel({
  setup,
  onDone,
}: {
  readonly setup: TwoStepSetup;
  readonly onDone: (on: boolean) => void;
}) {
  const [code, setCode] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const input = useRef<HTMLInputElement>(null);

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (busy || code.length !== CODE_LEN) return;
    setBusy(true);
    setErr(null);
    try {
      await commands.confirmTwoStepSetup(code);
      onDone(true);
    } catch (x) {
      setBusy(false);
      setCode("");
      setErr(
        isAppError(x) && x.kind === "WrongCode"
          ? "That code is not correct. Check the time on your phone and try again."
          : isAppError(x)
            ? x.message
            : "Two-step unlock could not be turned on.",
      );
      setTimeout(() => input.current?.focus(), 0);
    }
  }

  const cancel = () => {
    void commands.cancelTwoStepSetup().catch(() => {});
    onDone(false);
  };

  return (
    <form className="ts-panel" onSubmit={submit} aria-label="Set up two-step unlock">
      <div className="ts-qr-col">
        <ScanCode width={setup.qr_width} dark={setup.qr_dark} />
        <span className="set-note">Scan with your app</span>
      </div>
      <div className="ts-body">
        <span className="ts-title">Set up two-step unlock</span>
        <div className="ts-fld">
          <span id="ts-key-l">Or enter this key in your app</span>
          <div className="ts-key-row">
            <code aria-labelledby="ts-key-l" className="ts-key">
              {setup.key}
            </code>
            <button
              type="button"
              className="btn"
              aria-label="Copy key"
              onClick={() =>
                void copyText(setup.key.replace(/ /g, ""), 60_000).then(
                  () => setCopied(true),
                  () => {},
                )
              }
            >
              {copied ? "Copied" : "Copy"}
            </button>
          </div>
        </div>
        <div className="ts-fld">
          <span>Enter the code your app shows to confirm</span>
          <CodeBoxes
            inputRef={input}
            label="Code from your authenticator app"
            value={code}
            disabled={busy}
            invalid={err !== null}
            describedBy={err ? "ts-err" : undefined}
            onChange={setCode}
          />
          {err && (
            <span id="ts-err" role="alert" className="set-err">
              {err}
            </span>
          )}
        </div>
        <div className="ts-warn">
          <span aria-hidden="true">⚠</span>
          <span>
            The code key is stored on this device, sealed with your device key. It stops someone who has learned your
            passphrase from unlocking Hopkeel at this computer. It does not protect against someone who copies this
            device&apos;s files and also knows your passphrase.
          </span>
        </div>
        <div className="ts-actions">
          <button type="button" className="btn" disabled={busy} onClick={cancel}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={busy || code.length !== CODE_LEN}>
            Turn on
          </button>
        </div>
      </div>
    </form>
  );
}
