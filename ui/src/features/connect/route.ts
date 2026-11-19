import { remoteText } from "../../app/remoteText";
import type { ChainProgressDto } from "../../bindings";

export type NodeState = "idle" | "connecting" | "auth" | "up" | "failed";
/** One hop on the drawn route (this device is implicit, before the first). */
export type RouteNode = { readonly label: string; readonly state: NodeState; readonly failure?: string };

const STATE: Record<ChainProgressDto["state"]["type"], NodeState> = {
  Connecting: "connecting",
  Authenticating: "auth",
  Up: "up",
  Failed: "failed",
};
const WORD: Record<NodeState, string> = {
  idle: "waiting",
  connecting: "connecting",
  auth: "authenticating",
  up: "connected",
  failed: "failed",
};

/**
 * The route's hops: `expected` (the host's jumps then the host, known before connecting) overridden and extended by
 * the backend's progress, whose hop list is the real, flattened one.
 */
export function routeNodes(expected: readonly string[], progress: readonly ChainProgressDto[]): RouteNode[] {
  const byHop = new Map(progress.map((p) => [p.hop_index, p]));
  const n = Math.max(expected.length, ...progress.map((p) => p.hop_index + 1));
  const nodes = Array.from({ length: n }, (_, i): RouteNode => {
    const p = byHop.get(i);
    if (!p) return { label: expected[i] ?? "", state: "idle" };
    return p.state.type === "Failed"
      ? { label: p.label, state: "failed", failure: p.state.data }
      : { label: p.label, state: STATE[p.state.type] };
  });
  // Nested jumps put more hops before the destination than expected: until the backend reaches it, the
  // destination stays last (idle), so a jump host is never drawn, burst or announced as the destination.
  const dest = expected[expected.length - 1];
  if (dest !== undefined && !nodes.some((x) => x.label === dest)) nodes.push({ label: dest, state: "idle" });
  return nodes;
}

/** The node furthest along that has started, if any. */
const current = (nodes: readonly RouteNode[]) => {
  for (let i = nodes.length - 1; i >= 0; i--) if (nodes[i]?.state !== "idle") return i;
  return -1;
};

/** Title and subtitle under the route, as on the Connecting board. */
export function routeText(nodes: readonly RouteNode[], dest: string, reduced: boolean) {
  const failed = nodes.find((x) => x.state === "failed");
  if (failed)
    return {
      title: `Couldn’t reach ${dest}`,
      sub: `${failed.label}: ${failed.failure ?? "failed"} · Retry or edit the route`,
    };
  const title = `Connecting to ${dest}`;
  const at = current(nodes);
  if (reduced && at >= 0)
    return { title, sub: `hop ${at + 1} of ${nodes.length} · ${WORD[nodes[at]?.state ?? "idle"]}` };
  const jumps = nodes.slice(0, -1).map((x) => x.label);
  return { title, sub: jumps.length ? `through ${jumps.join(" → ")} · ${nodes.length} hops` : "direct" };
}

/** What the polite live region says: the furthest hop's state, or "Connected" once the destination is up. */
export function announce(nodes: readonly RouteNode[]): string {
  const at = current(nodes);
  const n = nodes[at];
  if (!n) return "";
  if (n.state === "up" && at === nodes.length - 1) return "Connected";
  return n.state === "failed" ? `${n.label}: failed, ${n.failure ?? ""}` : `${n.label}: ${WORD[n.state]}`;
}

/** How a dropped session's view reads (task R): lost (countdown or stopped), reconnecting (a try dialing), gave up. */
export type RunMode = "lost" | "reconnecting" | "gaveup";

/**
 * Where a dropped session's route broke: the last try's failed hop when it has one; otherwise the lost hop (found by
 * label, the destination when no hop is to blame) marked "connection lost", the hops before it up and after it pending.
 */
export function lostRoute(
  nodes: readonly RouteNode[],
  lost: string | null,
): { nodes: readonly RouteNode[]; at: number } {
  const failed = nodes.findIndex((x) => x.state === "failed");
  if (failed >= 0) return { nodes, at: failed };
  const found = lost === null ? -1 : nodes.findIndex((x) => x.label === lost);
  const at = found >= 0 ? found : nodes.length - 1;
  return {
    at,
    nodes: nodes.map((x, i): RouteNode => {
      if (i < at) return { label: x.label, state: "up" };
      return i === at
        ? { label: x.label, state: "failed", failure: "connection lost" }
        : { label: x.label, state: "idle" };
    }),
  };
}

/** Title and subtitle of a dropped session's view; `tries` is the run's length. Hop names and errors are remote text. */
export function runText(
  mode: RunMode,
  nodes: readonly RouteNode[],
  at: number,
  dest: string,
  reduced: boolean,
  retry: { readonly n: number; readonly at: number } | null,
  tries: number,
) {
  const of = retry ? ` · Try ${retry.n} of ${tries}` : "";
  if (mode === "reconnecting") {
    const { sub } = routeText(nodes, dest, reduced);
    return { title: `Reconnecting to ${remoteText(dest)}`, sub: `${remoteText(sub)}${of}` };
  }
  const hop = remoteText(nodes[at]?.label ?? dest);
  const why = remoteText(nodes[at]?.failure ?? "connection lost");
  if (mode === "gaveup")
    return { title: `Gave up after ${retry?.n ?? tries} tries`, sub: `Last error · ${hop}: ${why}`, note: why };
  return { title: `Connection to ${hop} lost`, sub: `${hop}: ${why}${retry?.at ? of : ""}` };
}
