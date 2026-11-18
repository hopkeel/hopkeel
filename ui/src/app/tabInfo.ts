import type { ChainProgressDto } from "../bindings";
import { HOP_LABEL, type Session } from "../state/sessions";

/** What a tab's dot and a route-card node show. Failed is a closed session with an error or a failed hop. */
export type Status = "up" | "connecting" | "failed" | "closed";
export const STATUS_LABEL = {
  up: "Connected",
  connecting: "Connecting",
  failed: "Failed",
  closed: "Closed",
} as const satisfies Record<Status, string>;

/** PROD for a prod/production tag, STG for staging/stg, else null. */
export function envTag(tags: readonly string[]): "PROD" | "STG" | null {
  const t = tags.map((x) => x.toLowerCase());
  if (t.includes("prod") || t.includes("production")) return "PROD";
  if (t.includes("staging") || t.includes("stg")) return "STG";
  return null;
}

export function sessionStatus(s: Pick<Session, "state" | "error" | "progress">): Status {
  if (s.state !== "closed") return s.state;
  return s.error || s.progress.some((p) => p.state.type === "Failed") ? "failed" : "closed";
}

export const hopStatus = (p: ChainProgressDto): Status =>
  p.state.type === "Up" ? "up" : p.state.type === "Failed" ? "failed" : "connecting";
export const hopText = (p: ChainProgressDto) => (p.state.type === "Failed" ? p.state.data : HOP_LABEL[p.state.type]);

/** The route card's status line. `hops` is the host's chain length (jumps + 1) when known, else 0. */
export function routeLine(s: Session, hops: number): string {
  const n = Math.max(hops, s.progress.length);
  switch (sessionStatus(s)) {
    case "up": {
      const j = n - 1;
      return j > 0 ? `Connected through ${j} jump${j === 1 ? "" : "s"}` : "Connected directly";
    }
    case "connecting": {
      const at = s.progress.find((p) => p.state.type !== "Up") ?? s.progress[s.progress.length - 1];
      if (!at) return "Connecting";
      // Without a saved host the chain length is unknown, so no "of M".
      return hops > 0 ? `Connecting · hop ${at.hop_index + 1} of ${n}` : `Connecting · hop ${at.hop_index + 1}`;
    }
    case "failed": {
      const f = s.progress.find((p) => p.state.type === "Failed");
      if (f?.state.type === "Failed") return `Failed at hop ${f.hop_index + 1} · ${f.state.data}`;
      return `Failed · ${s.error?.message ?? s.reason ?? "connection failed"}`;
    }
    case "closed":
      return s.reason ? `Closed · ${s.reason}` : "Closed";
  }
}
