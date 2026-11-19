import type { CSSProperties } from "react";

const C = 56.5; // circumference of r = 9

/**
 * The countdown ring: a CSS animation over one period, started at the elapsed part, so no JS runs per frame. Reduced
 * motion shows the arc where it was when the code loaded. Re-key it on each new code to resync.
 */
export function CodeRing({ period, remaining }: { period: number; remaining: number }) {
  const elapsed = Math.max(0, period - remaining);
  const style = {
    "--ring-period": `${period}s`,
    "--ring-delay": `-${elapsed}s`,
    "--ring-static": `${(C * elapsed) / period}`,
  } as CSSProperties; // custom properties are not in CSSProperties
  return (
    <svg className="totp-ring" width="22" height="22" viewBox="0 0 22 22" aria-hidden="true" style={style}>
      <circle cx="11" cy="11" r="9" className="totp-ring-track" />
      <circle cx="11" cy="11" r="9" className="totp-ring-arc" />
    </svg>
  );
}
