import { useEffect } from "react";
import { commands, type RouteTarget } from "../../bindings";
import { errText } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { useExtVersion } from "../prefs";
import { extensionSignal, useExtensionPrefs } from "../registry";
import { DOCKER_CMDS, parseDf, parsePs, parseStats, type Container, type Df, type Usage } from "./parse";

export const ID = "docker";
/** One host's last poll: no Docker (ps exited 127), an error, or its containers, usage and disk use. */
export type Snapshot =
  | { kind: "missing" }
  | { kind: "error"; message: string }
  | { kind: "ok"; containers: Container[]; usage: Map<string, Usage>; df: Df | null };

/** Latest poll by backend session id (container lists and sizes only: inspect, env and logs stay in component state). */
const results = new Map<string, Snapshot>();
const startedAt = new Map<string, { at: number; prefix: string }>();
/** Polls started per session: a result is kept only if no later poll has started since (R-07). */
const seq = new Map<string, number>();

/** Test seam. */
export const resetDocker = () => {
  results.clear();
  startedAt.clear();
  seq.clear();
};

const prune = () => {
  const live = new Set(Object.values(useSessions.getState().sessions).map((s) => s.backendId));
  for (const m of [results, startedAt, seq]) for (const k of m.keys()) if (!live.has(k)) m.delete(k);
};

const route = (key: string): RouteTarget => ({ Session: key });
const exec = (key: string, command: string, args: string[]) => commands.extExec(route(key), ID, command, args);

/** The Docker command option, checked against the rows' list (a stored value outside it falls back to docker). */
// Widened only to call includes with an unknown.
export const prefixOf = (v: unknown): string =>
  (DOCKER_CMDS as readonly unknown[]).includes(v) ? String(v) : "docker";

async function poll(key: string, prefix: string, ms: number, sig: AbortSignal, force = false) {
  const last = startedAt.get(key);
  if (!force && last && last.prefix === prefix && Date.now() - last.at < ms / 2) return;
  startedAt.set(key, { at: Date.now(), prefix });
  const mine = (seq.get(key) ?? 0) + 1;
  seq.set(key, mine);
  let snap: Snapshot;
  try {
    const ps = await exec(key, "ps", [prefix]);
    if (ps.exit === 127) snap = { kind: "missing" };
    else if (ps.exit !== 0) snap = { kind: "error", message: `${prefix} ps failed (${ps.exit ?? "timed out"})` };
    else {
      const [st, df] = await Promise.all([exec(key, "stats", [prefix]), exec(key, "system_df", [prefix])]);
      snap = { kind: "ok", containers: parsePs(ps.stdout), usage: parseStats(st.stdout), df: parseDf(df.stdout) };
    }
  } catch (err) {
    snap = { kind: "error", message: errText(err) };
  }
  if (sig.aborted || seq.get(key) !== mine) return;
  prune();
  results.set(key, snap);
  useExtVersion.setState((v) => ({ version: v.version + 1 }));
}

/** This host's snapshot (re-renders on each poll), polling while `shown` (mounted and not hidden by another
 * maximized region) and `tabId` is the active tab. */
export function useDocker(key: string | null, tabId: string, shown = true): Snapshot | undefined {
  const { options } = useExtensionPrefs(ID);
  const active = useUi((u) => u.active === tabId);
  const prefix = prefixOf(options.cmd);
  const every = options.every;
  useEffect(() => {
    const sig = extensionSignal(ID);
    if (!active || !shown || !key || sig.aborted) return;
    const ms = Number(every) * 1000;
    const tick = () => void poll(key, prefix, ms, sig);
    tick();
    const t = setInterval(tick, ms);
    const stop = () => clearInterval(t);
    sig.addEventListener("abort", stop, { once: true });
    return () => {
      stop();
      sig.removeEventListener("abort", stop);
    };
  }, [active, shown, key, every, prefix]);
  useExtVersion((v) => v.version);
  return key ? results.get(key) : undefined;
}

export const snapshotOf = (key: string | null) => (key ? results.get(key) : undefined);

/**
 * Runs a Docker action row, then polls again. Resolves to null on success, else a message: the command's own error
 * text, or a note that it is still running (ext_exec stops waiting after 20 s; `compose pull` may take longer).
 */
export async function runDocker(key: string, prefix: string, command: string, args: string[]): Promise<string | null> {
  let msg: string | null;
  try {
    const o = await exec(key, command, [prefix, ...args]);
    msg =
      o.exit === 0
        ? null
        : o.exit === null
          ? "Still running after 20 seconds. Refresh in a while to see the result."
          : o.stdout.trim().split("\n").slice(-3).join("\n") || `Failed (exit ${o.exit}).`;
  } catch (err) {
    msg = errText(err);
  }
  refreshDocker(key, prefix);
  return msg;
}

/** Polls now, whatever the interval. */
export function refreshDocker(key: string, prefix: string) {
  const sig = extensionSignal(ID);
  if (!sig.aborted) void poll(key, prefix, 0, sig, true);
}

/** Reads one row's raw output (inspect, logs, the prune preview); null on an error or a non-zero exit. */
export async function readDocker(key: string, prefix: string, command: string, args: string[] = []) {
  try {
    const o = await exec(key, command, [prefix, ...args]);
    return o.exit === 0 ? o.stdout : null;
  } catch {
    return null;
  }
}
