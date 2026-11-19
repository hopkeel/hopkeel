import { useId, useMemo, useState } from "react";
import type { TotpTarget } from "../../bindings";
import { CodeRing } from "./CodeRing";
import { TOTP_RISK_SHORT, copyCode, formatCode, useTotpCode } from "./useTotpCode";
import "./totp.css";

/** The rail's One-time code card: the code, its ring and Copy. Refetched once per period. */
export function TotpCard({ hostId }: { hostId: string }) {
  const target = useMemo<TotpTarget>(() => ({ type: "Host", value: hostId }), [hostId]);
  const { code, err } = useTotpCode(target);
  const [note, setNote] = useState("");
  const riskId = useId();
  if (err) return <p className="dim">{err}</p>;
  if (!code) return null;
  return (
    <>
      <div className="totp-card" title={TOTP_RISK_SHORT}>
        <CodeRing key={code.code + code.remaining} period={code.period} remaining={code.remaining} />
        <span className="totp-code">{formatCode(code.code)}</span>
        <span className="grow" />
        <button
          type="button"
          className="btn btn-sm"
          aria-label="Copy code"
          aria-describedby={riskId}
          onClick={() =>
            copyCode(code.code).then(
              () => setNote("Copied · clears in 30 s"),
              () => setNote("Copy failed."),
            )
          }
        >
          Copy
        </button>
      </div>
      <span id={riskId} className="sr">
        {TOTP_RISK_SHORT}
      </span>
      <span role="status" className="totp-note">
        {note}
      </span>
    </>
  );
}
