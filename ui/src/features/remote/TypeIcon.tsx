import type { GuacConnection } from "../../bindings";
import { isPool, typeWords } from "./words";

const LINE = { fill: "none", stroke: "currentColor", strokeWidth: 1.3, strokeLinecap: "round" } as const;

/** A connection's type as an icon (M3b G8): a monitor for a remote desktop (RDP or VNC), a prompt for a terminal
 * (SSH), stacked screens for a pool. Labelled with its words, so the icon is never the only cue. */
export function TypeIcon({ c }: Readonly<{ c: Pick<GuacConnection, "protocol" | "pool"> }>) {
  const words = typeWords(c);
  return (
    <svg className="rf-type" width="14" height="14" viewBox="0 0 14 14" role="img" aria-label={words}>
      <title>{words}</title>
      {isPool(c) ? (
        <>
          {/* The back screen stops where the front one covers it: no fill, so any row colour shows through. */}
          <path d="M3.5 4.5v-2a1 1 0 0 1 1-1h7a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1h-1" {...LINE} />
          <rect x="1.5" y="4.5" width="9" height="6" rx="1" {...LINE} />
          <path d="M4 12.5h4" {...LINE} />
        </>
      ) : c.protocol === "ssh" ? (
        <>
          <rect x="1.5" y="2" width="11" height="10" rx="1.5" {...LINE} />
          <path d="M4 5.5l2 1.5-2 1.5M7.5 9h2.5" {...LINE} strokeLinejoin="round" />
        </>
      ) : (
        <>
          <rect x="1.5" y="2" width="11" height="7.5" rx="1.2" {...LINE} />
          <path d="M5 12h4M7 9.5V12" {...LINE} />
        </>
      )}
    </svg>
  );
}
