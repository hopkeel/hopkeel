import { useState } from "react";

/** A filled vault code that waited behind another prompt: says it may be stale and offers the current one. */
export function WaitedCode({
  onRefresh,
  onCode,
}: Readonly<{ onRefresh?: () => Promise<string>; onCode: (code: string) => void }>) {
  const [err, setErr] = useState<string | null>(null);
  const refresh = async () => {
    if (!onRefresh) return;
    try {
      onCode(await onRefresh());
      setErr(null);
    } catch {
      setErr("Could not get the current code. Type it from your authenticator app.");
    }
  };
  return (
    <>
      <span className="totp-filled">
        Filled from the vault · it may have expired while this waited
        {onRefresh && (
          <button type="button" className="btn btn-sm" onClick={() => void refresh()}>
            Refresh code
          </button>
        )}
      </span>
      {err && (
        <span role="alert" className="err">
          {err}
        </span>
      )}
    </>
  );
}
