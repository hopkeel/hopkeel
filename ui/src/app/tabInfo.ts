import { protocolLabel } from "../features/remote/words";
import type { ChainProgressDto, HostSummary } from "../bindings";
import { useHosts } from "../state/hosts";
import { HOP_LABEL, useSessions, type Session } from "../state/sessions";
import { useSettings } from "../state/tabs";

/** What a tab's dot and a route-card node show. Failed is a closed session with an error or a failed hop. */
export type Status = "idle" | "up" | "connecting" | "failed" | "closed";
export const STATUS_LABEL = {
  idle: "Not connected (restored)",
  up: "Connected",
  connecting: "Connecting",
  failed: "Failed",
  closed: "Closed",
} as const satisfies Record<Status, string>;

/** What a session is running: its program title, else (local) the foreground program; null when `show` is off. */
export const programTitleOf = (s: Pick<Session, "oscTitle" | "foreground"> | undefined, show: boolean) =>
  show && s ? (s.oscTitle ?? s.foreground) : null;

/** The session's program title, following the "Show program titles in tabs" setting. */
export function useProgramTitle(id: string): string | null {
  const show = useSettings((s) => s.programTitles);
  return useSessions((st) => programTitleOf(st.sessions[id], show));
}

/** PROD for a prod/production tag, STG for staging/stg, else null. */
export function envTag(tags: readonly string[]): "PROD" | "STG" | null {
  const t = tags.map((x) => x.toLowerCase());
  if (t.includes("prod") || t.includes("production")) return "PROD";
  if (t.includes("staging") || t.includes("stg")) return "STG";
  return null;
}

export function sessionStatus(s: Pick<Session, "state" | "error" | "progress">): Status {
  if (s.state !== "closed") return s.state;
  // A remote desktop tab waiting on a sign-in (restored, signed out or expired): nothing failed, it isn't connected.
  if (s.error?.kind === "SignedOut" || s.error?.kind === "SignInNeeded") return "idle";
  return s.error || s.progress.some((p) => p.state.type === "Failed") ? "failed" : "closed";
}

export const hopStatus = (p: ChainProgressDto): Status =>
  p.state.type === "Up" ? "up" : p.state.type === "Failed" ? "failed" : "connecting";
export const hopText = (p: ChainProgressDto) => (p.state.type === "Failed" ? p.state.data : HOP_LABEL[p.state.type]);

/** Chain length (jumps + 1) of a saved host, so "hop 2 of 3" can count hops not reached yet; 0 when unknown. */
export const chainHops = (host: Pick<HostSummary, "chain_labels"> | null | undefined) =>
  host ? host.chain_labels.length + 1 : 0;
export const useChainHops = (hostId: string | null | undefined) =>
  useHosts((h) => chainHops(hostId ? h.hosts.find((x) => x.id === hostId) : undefined));

/** One hop (or none known): a direct connection, which never shows a hop line (owner, 2026-11-18). */
export const isDirect = (s: Pick<Session, "progress">, hops: number) => Math.max(hops, s.progress.length) <= 1;

/** The route card's status line. `hops` is the host's chain length (jumps + 1) when known, else 0. */
export function routeLine(s: Session, hops: number): string {
  const n = Math.max(hops, s.progress.length);
  const status = sessionStatus(s);
  // A remote desktop has no route of ours: the server reaches the desktop (M3b).
  const rd = s.target.remote;
  if (rd && status === "up") return `Remote desktop · ${protocolLabel(rd.protocol)} · ${rd.serverName}`;
  if (rd && status === "connecting") return `Connecting · ${protocolLabel(rd.protocol)} · ${rd.serverName}`;
  // The local terminal has no route: it is a shell starting or running on this machine.
  if (s.target.local && status === "up") return "Running · local shell";
  if (s.target.local && status === "connecting") return "Starting shell";
  switch (status) {
    case "idle":
      return STATUS_LABEL.idle;
    case "up": {
      const j = n - 1;
      return j > 0 ? `Connected through ${j} jump${j === 1 ? "" : "s"}` : "Connected · direct";
    }
    case "connecting": {
      const at = s.progress.find((p) => p.state.type !== "Up") ?? s.progress[s.progress.length - 1];
      if (!at || n <= 1) return "Connecting";
      // Without a saved host the chain length is unknown, so no "of M".
      return hops > 0 ? `Connecting · hop ${at.hop_index + 1} of ${n}` : `Connecting · hop ${at.hop_index + 1}`;
    }
    case "failed": {
      const f = s.progress.find((p) => p.state.type === "Failed");
      if (f?.state.type === "Failed")
        return n <= 1 ? `Failed · ${f.state.data}` : `Failed at hop ${f.hop_index + 1} · ${f.state.data}`;
      return `Failed · ${s.error?.message ?? s.reason ?? "connection failed"}`;
    }
    case "closed":
      return s.reason ? `Closed · ${s.reason}` : "Closed";
  }
}
