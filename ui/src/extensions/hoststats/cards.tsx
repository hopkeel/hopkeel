import { useEffect, type ReactNode } from "react";
import { commands } from "../../bindings";
import { useSessions, type Session } from "../../state/sessions";
import { useUi } from "../../state/ui";
import type { ExtRailCard } from "../types";
import { extensionSignal, useExtensionPrefs } from "../registry";
import { useExtStore, useExtVersion } from "../prefs";
import { errText } from "../../state/hosts";
import { parseProbe, type Disk, type HostStats } from "./parse";
import "./hoststats.css";
import { IS_MAC, IS_WINDOWS } from "../../app/platform";
import { place, runKey } from "../session";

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

/** P122: the probe reads /proc, so on a macOS or Windows local tab Host Stats shows no card and runs nothing. */
const unsupported = (s: Session | undefined) => !!s?.target.local && (IS_MAC || IS_WINDOWS);
const keyOf = (s: Session | undefined) => (unsupported(s) ? null : runKey(s));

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

/** Main.dc.html's disk sizes (P118): GB when the total is at least 1 GB, else MB; whole from 10 up, one decimal
 * below ("0.2 / 1 GB", "412 / 500 GB"). */
const disk = (usedKb: number, totalKb: number) => {
  const [unit, div] = totalKb >= 1 << 20 ? ["GB", 1 << 20] : ["MB", 1 << 10];
  const n = (kb: number) => (kb / div >= 10 ? String(Math.round(kb / div)) : String(Number((kb / div).toFixed(1))));
  return { pair: `${n(usedKb)} / ${n(totalKb)} ${unit}`, of: `${n(usedKb)} ${unit} of ${n(totalKb)} ${unit} used` };
};
const gb = (kb: number) => (kb >= 1 << 20 ? `${(kb / (1 << 20)).toFixed(1)} GB` : `${Math.round(kb / 1024)} MB`);

type Options = Record<string, unknown>;
/** `body` returns the card's content; null shows `empty` (or nothing at all when `empty` is not given). */
function Stat({
  session,
  empty,
  body,
}: {
  session: Session;
  empty?: string;
  body: (s: HostStats, o: Options) => ReactNode;
}) {
  const { options } = useExtensionPrefs(ID);
  usePolling(session, options.every);
  useExtVersion((v) => v.version);
  const e = results.get(keyOf(session) ?? "");
  if (!e) return <p className="dim">Reading…</p>;
  if (e.error)
    return (
      <p className="warn-text" role="status">
        {e.error}
      </p>
    );
  if (!e.stats) return <p className="dim">{`Not available on ${place(session.target.local)}`}</p>;
  return body(e.stats, options) ?? (empty ? <p className="dim">{empty}</p> : null);
}

/** A key/value line as the rail's own cards draw it: a dim key, then the value (mono when asked). */
const Row = ({ k, mono, title, children }: { k: ReactNode; mono?: boolean; title?: string; children: ReactNode }) => (
  <div className="kv" title={title}>
    <dt>{k}</dt>
    <dd className={mono ? "mono" : undefined}>{children}</dd>
  </div>
);
const rows = (r: ReactNode[], cls = "") => (r.length ? <dl className={`kvs ${cls}`.trim()}>{r}</dl> : null);

const stats = (s: Session | undefined) => results.get(keyOf(s) ?? "")?.stats ?? null;
/** Up, so the card shows and polls: an SSH tab, or the local tab on Linux (P122). */
const live = (s: Session | undefined): s is Session => keyOf(s) !== null;

export type Level = "ok" | "warn" | "crit";
/** A mount's level (P105): amber at or above the card's warn setting, red at 95% or more. */
export const levelOf = (pct: number, warn: unknown): Level =>
  pct >= 95 ? "crit" : pct >= Number(warn) ? "warn" : "ok";
/** The "Warn at disk use" option's spec (index.ts declares it). */
export const WARN = { default: 80, min: 50, max: 99 } as const;
/** The warn setting outside React (the header summary is a plain function): what `optionValues` gives the body for
 * this percent option (registry.ts `valid`), read straight from the store. */
const warnNow = () => {
  const v = useExtStore.getState()[ID]?.options?.warn;
  return typeof v === "number" && v >= WARN.min && v <= WARN.max ? v : WARN.default;
};

const R = 28;
const C = 2 * Math.PI * R;
/** All shown mounts as one 72 px ring, a segment each sized by its share of the total space, with the total use beside
 * it; then up to 5 mounts with a bar each. A mount keeps one colour (`--hs-c0..4`, by mount name so it does not move
 * when fullness reorders the list) on its segment and bar; at the warn level an amber or red arc rings its segment and
 * its bar is outlined the same. */
function Disks({ disks, warn }: { disks: readonly Disk[]; warn: unknown }) {
  const top = disks[0];
  if (!top) return null;
  const shown = disks.slice(0, 5);
  const byName = shown.map((d) => d.mount).sort();
  const colour = (d: Disk) => byName.indexOf(d.mount);
  const totalKb = shown.reduce((n, d) => n + d.totalKb, 0);
  const usedKb = shown.reduce((n, d) => n + d.usedKb, 0);
  const pct = Math.round((100 * usedKb) / totalKb);
  const lv = levelOf(top.pct, warn);
  const lens = shown.map((d) => (C * Math.min(d.usedKb, d.totalKb)) / totalKb);
  // pathLength = C, so the outer warning arc takes the same dash numbers as its segment.
  const seg = (i: number) => ({
    cx: 36,
    cy: 36,
    pathLength: C,
    strokeDasharray: `${(lens[i] ?? 0).toFixed(1)} ${C.toFixed(1)}`,
    strokeDashoffset: (-lens.slice(0, i).reduce((a, b) => a + b, 0)).toFixed(1),
    transform: "rotate(-90 36 36)",
  });
  return (
    <div className="hs-disk">
      <div className="hs-top">
        <svg width="72" height="72" viewBox="0 0 72 72" role="img" aria-label={`All disks ${pct}% used`}>
          <circle className="hs-track" cx="36" cy="36" r={R} />
          {shown.map((d, i) => (
            <circle key={d.mount} className="hs-arc" data-c={colour(d)} r={R} {...seg(i)} />
          ))}
          {shown.map(
            (d, i) =>
              levelOf(d.pct, warn) !== "ok" && (
                <circle key={d.mount} className="hs-flag" data-level={levelOf(d.pct, warn)} r={34} {...seg(i)} />
              ),
          )}
          <text className="hs-pct" x="36" y="40" textAnchor="middle">
            {pct}%
          </text>
        </svg>
        <div className="hs-side">
          <span>{shown.length > 1 ? `${shown.length} disks` : <span className="mono">{top.mount}</span>}</span>
          <span className="dim">{disk(usedKb, totalKb).of}</span>
          {lv !== "ok" && (
            <span className="hs-above" data-level={lv}>
              <span className="mono">{top.mount}</span> above {Number(warn)}%
            </span>
          )}
        </div>
      </div>
      {shown.map((d) => (
        <div key={d.mount} className="hs-mount">
          <div className="hs-mline">
            <span className="mono">{d.mount}</span>
            <span className="dim" data-level={levelOf(d.pct, warn)}>
              {disk(d.usedKb, d.totalKb).pair}
            </span>
          </div>
          <div
            className="hs-bar"
            role="progressbar"
            aria-label={`${d.mount} disk usage`}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={d.pct}
            data-level={levelOf(d.pct, warn)}
          >
            <div data-c={colour(d)} data-level={levelOf(d.pct, warn)} style={{ width: `${Math.min(d.pct, 100)}%` }} />
          </div>
        </div>
      ))}
    </div>
  );
}

export const diskCard: ExtRailCard = {
  id: "disk",
  title: "Disk usage",
  order: 45,
  summary: ({ session }) => {
    const d = stats(session)?.disks[0];
    return d ? `${d.pct}%` : null;
  },
  summaryTone: ({ session }) => {
    const d = stats(session)?.disks[0];
    const lv = d ? levelOf(d.pct, warnNow()) : "ok";
    return lv === "crit" ? "danger" : lv === "warn" ? "warn" : null;
  },
  render: ({ session }) =>
    live(session) && <Stat session={session} body={(s, o) => <Disks disks={s.disks} warn={o.warn} />} />,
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
        body={(s) =>
          rows([
            <Row key="used" k="Used">
              {s.mem.pct}%{" "}
              <span className="dim">
                {gb(s.mem.usedKb)} of {gb(s.mem.totalKb)}
              </span>
            </Row>,
            ...(s.load
              ? [
                  <Row key="load" k="Load" mono>
                    {s.load.join("  ")}
                  </Row>,
                ]
              : []),
          ])
        }
      />
    ),
};

/** A command line's program: its first word without the path ("node"); a kernel thread ("[kworker/0:1]") whole. */
const program = (cmd: string) => {
  const w = cmd.split(" ")[0] ?? "";
  return w.startsWith("[") ? w : (w.split("/").pop() ?? w);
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
          rows(
            s.procs.map((p) => (
              // P118 (Main.dc.html): the program, its CPU; the masked command line (P51) as the row's title.
              <Row key={p.pid} k={program(p.cmd)} mono title={p.cmd}>
                {p.cpu}% cpu
              </Row>
            )),
            "hs-procs",
          )
        }
      />
    ),
};
