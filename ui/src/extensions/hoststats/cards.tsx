import { useEffect, type ReactNode } from "react";
import { commands } from "../../bindings";
import { useSessions, type Session } from "../../state/sessions";
import { useUi } from "../../state/ui";
import type { ExtRailCard } from "../types";
import { extensionSignal, useExtensionPrefs } from "../registry";
import { useExtVersion } from "../prefs";
import { errText } from "../../state/hosts";
import { parseProbe, type HostStats } from "./parse";
import { LOCAL_NOT_YET, notYetHere, place, runKey } from "../session";

export const ID = "hoststats";
type Entry = { stats: HostStats | null; error?: string };
/** Latest probe by backend session id. Card summaries are plain functions, so they read this directly. */
const results = new Map<string, Entry>();
const startedAt = new Map<string, number>();
/** Probes started per session: a response is kept only if no later probe has started since (R-07). */
const seq = new Map<string, number>();
/** Sessions with a probe still running: a tick then skips, so a slow host never piles calls up. */
const inflight = new Set<string>();

/** Test seam: forgets every result. */
export const resetStats = () => {
  results.clear();
  startedAt.clear();
  seq.clear();
  inflight.clear();
};

/** Keeps only the sessions that still exist, so closed ones leave nothing behind. */
function prune() {
  const live = new Set(Object.values(useSessions.getState().sessions).map((s) => s.backendId));
  for (const m of [results, startedAt, seq]) for (const k of m.keys()) if (!live.has(k)) m.delete(k);
}

/** One probe per session per interval, shared by the three cards: a sibling that just ran makes this a no-op. */
async function probe(key: string, ms: number, sig: AbortSignal) {
  const last = startedAt.get(key);
  if (inflight.has(key) || (last !== undefined && Date.now() - last < ms / 2)) return;
  startedAt.set(key, Date.now());
  const mine = (seq.get(key) ?? 0) + 1;
  seq.set(key, mine);
  inflight.add(key);
  let e: Entry;
  try {
    e = { stats: parseProbe((await commands.extExec({ Session: key }, ID, "probe", [])).stdout) };
  } catch (err) {
    e = { stats: null, error: errText(err) };
  } finally {
    inflight.delete(key);
  }
  if (sig.aborted || seq.get(key) !== mine) return;
  prune();
  results.set(key, e);
  // The rail follows this counter, so the summaries (plain functions) redraw with the new numbers.
  useExtVersion.setState((v) => ({ version: v.version + 1 }));
}

const keyOf = runKey;

/** Polls while this card is on screen (mounted by the rail) and its tab is the active one. */
function usePolling(s: Session, every: unknown) {
  const active = useUi((u) => u.active === s.tab);
  const key = keyOf(s);
  useEffect(() => {
    const sig = extensionSignal(ID);
    if (!active || !key || sig.aborted) return;
    const ms = Number(every) * 1000;
    const tick = () => void probe(key, ms, sig);
    tick();
    const t = setInterval(tick, ms);
    const stop = () => clearInterval(t);
    sig.addEventListener("abort", stop, { once: true });
    return () => {
      stop();
      sig.removeEventListener("abort", stop);
    };
  }, [active, key, every]);
}

const gb = (kb: number) => (kb >= 1 << 20 ? `${(kb / (1 << 20)).toFixed(1)} GB` : `${Math.round(kb / 1024)} MB`);

type Options = Record<string, unknown>;
/** `body` returns the card's rows; none shows `empty` (or nothing at all when `empty` is not given). */
function Stat({
  session,
  empty,
  body,
}: {
  session: Session;
  empty?: string;
  body: (s: HostStats, o: Options) => ReactNode[];
}) {
  const { options } = useExtensionPrefs(ID);
  usePolling(session, options.every);
  useExtVersion((v) => v.version);
  if (notYetHere(session)) return <p className="dim">{LOCAL_NOT_YET}</p>;
  const e = results.get(keyOf(session) ?? "");
  if (!e) return <p className="dim">Reading…</p>;
  if (e.error)
    return (
      <p className="warn-text" role="status">
        {e.error}
      </p>
    );
  if (!e.stats) return <p className="dim">{`Not available on ${place(session.target.local)}`}</p>;
  const rows = body(e.stats, options);
  if (rows.length) return <dl className="kvs">{rows}</dl>;
  return empty ? <p className="dim">{empty}</p> : null;
}

const Row = ({ k, children }: { k: ReactNode; children: ReactNode }) => (
  <div className="kv">
    <dt className="mono">{k}</dt>
    <dd>{children}</dd>
  </div>
);

const stats = (s: Session | undefined) => results.get(keyOf(s) ?? "")?.stats ?? null;
/** Up, so the card shows: polling (an SSH or local tab), or the Windows local tab's note. */
const live = (s: Session | undefined): s is Session => keyOf(s) !== null || (notYetHere(s) && s?.state === "up");

export const diskCard: ExtRailCard = {
  id: "disk",
  title: "Disk usage",
  order: 45,
  summary: ({ session }) => {
    const d = stats(session)?.disks[0];
    return d ? `${d.pct}%` : null;
  },
  render: ({ session }) =>
    live(session) && (
      <Stat
        session={session}
        body={(s, o) =>
          s.disks.slice(0, 5).map((d) => (
            <Row key={d.mount} k={d.mount}>
              {d.pct >= Number(o.warn) && (
                <span className="warn-text" role="img" aria-label="above the warning level">
                  !{" "}
                </span>
              )}
              <span className={d.pct >= Number(o.warn) ? "warn-text" : undefined}>{d.pct}%</span>{" "}
              <span className="dim">
                {gb(d.usedKb)} of {gb(d.totalKb)}
              </span>
            </Row>
          ))
        }
      />
    ),
};

export const memoryCard: ExtRailCard = {
  id: "memory",
  title: "Memory",
  order: 46,
  summary: ({ session }) => {
    const m = stats(session)?.mem;
    return m ? `${m.pct}%` : null;
  },
  render: ({ session }) =>
    live(session) && (
      <Stat
        session={session}
        body={(s) => [
          <Row key="used" k="Used">
            {s.mem.pct}%{" "}
            <span className="dim">
              {gb(s.mem.usedKb)} of {gb(s.mem.totalKb)}
            </span>
          </Row>,
          ...(s.load
            ? [
                <Row key="load" k="Load">
                  {s.load.join("  ")}
                </Row>,
              ]
            : []),
        ]}
      />
    ),
};

export const processesCard: ExtRailCard = {
  id: "processes",
  title: "Processes",
  order: 47,
  defaultHidden: true,
  summary: ({ session }) => (stats(session)?.procs.length ? "top 5" : null),
  render: ({ session }) =>
    live(session) && (
      <Stat
        session={session}
        empty={`CPU order not available on ${place(session.target.local)}`}
        body={(s) =>
          s.procs.map((p) => (
            <Row key={p.pid} k={`${p.cpu}%`}>
              <span className="mono">{p.cmd}</span>
            </Row>
          ))
        }
      />
    ),
};
