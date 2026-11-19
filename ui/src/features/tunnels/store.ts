import { Channel } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import { commands, TUNNEL_EVENT, type TunnelDto, type TunnelState, type TunnelStatus } from "../../bindings";
import { errText } from "../../state/hosts";

/** A row's identity: a folder's tunnel appears once per host below it. */
export const rowKey = (r: { id: string; host_id: string | null }) => `${r.id}:${r.host_id ?? ""}`;

const LOOPBACK = ["127.0.0.1", "::1", "localhost"];
export const isLoopback = (addr: string) => LOOPBACK.includes(addr);
export const isLive = (s: TunnelState) => s === "starting" || s === "up";

type Store = {
  rows: TunnelDto[];
  /** A Start waiting for the "Listen on all networks?" confirmation. */
  confirm: TunnelDto | null;
  /** Last start/stop failure, keyed by row. */
  failed: Record<string, string>;
  /** Why the last list failed to load; the list shown is the last good one. */
  error: string | null;
  refresh: () => Promise<void>;
};

export const useTunnels = create<Store>(() => ({ rows: [], confirm: null, failed: {}, error: null, refresh }));

let generation = 0;
/** Statuses that arrived while a list was in flight: the list may predate them, so they are applied again on top. */
let late: TunnelStatus[] | null = null;
async function refresh() {
  const mine = ++generation;
  late ??= [];
  try {
    const rows = await commands.listTunnels();
    if (mine !== generation) return;
    useTunnels.setState({ rows, error: null });
  } catch (e) {
    // Keeps the last list; the Tunnels tab and editor say why it may be stale.
    if (mine === generation) useTunnels.setState({ error: errText(e) });
  }
  if (mine !== generation) return;
  const again = late ?? [];
  late = null;
  again.forEach(apply);
}

const STATES: Record<TunnelState, true> = { starting: true, up: true, error: true, stopped: true };
const isNum = (x: unknown) => typeof x === "number" && Number.isFinite(x);
const isStr = (x: unknown) => typeof x === "string";

/** A `tunnel` event or channel payload (TS-10). */
export function isTunnelStatus(x: unknown): x is TunnelStatus {
  if (typeof x !== "object" || x === null) return false;
  const o: Record<string, unknown> = { ...x };
  return (
    isStr(o.run_id) &&
    isStr(o.tunnel_id) &&
    isStr(o.host_id) &&
    isStr(o.state) &&
    Object.prototype.hasOwnProperty.call(STATES, o.state) &&
    (o.bound_port === null || isNum(o.bound_port)) &&
    (o.error === null || isStr(o.error)) &&
    (o.up_since === null || isNum(o.up_since)) &&
    isNum(o.up) &&
    isNum(o.down)
  );
}

/** Runs whose unknown row already caused a reload: a run of a deleted tunnel or host must not reload on every event. */
const reloadedFor = new Set<string>();

/** Folds a run's status into its row; an unknown row means the list is stale, so reload it (once per run). */
export function apply(s: TunnelStatus) {
  late?.push(s);
  const { rows } = useTunnels.getState();
  if (!rows.some((r) => r.id === s.tunnel_id && r.host_id === s.host_id)) {
    if (reloadedFor.has(s.run_id)) return;
    reloadedFor.add(s.run_id);
    return void refresh();
  }
  const stopped = s.state === "stopped";
  useTunnels.setState({
    rows: rows.map((r) =>
      r.id === s.tunnel_id && r.host_id === s.host_id
        ? {
            ...r,
            run_id: stopped ? null : s.run_id,
            state: s.state,
            bound_port: stopped ? null : s.bound_port,
            error: stopped ? null : s.error,
            up_since: stopped ? null : s.up_since,
            up: stopped ? 0 : s.up,
            down: stopped ? 0 : s.down,
          }
        : r,
    ),
  });
}

/** Every run's changes arrive on the app-wide `tunnel` event (auto-started runs have no channel). Returns the unlisten. */
export function listenTunnels() {
  const un = listen<unknown>(TUNNEL_EVENT, ({ payload }) => {
    if (isTunnelStatus(payload)) apply(payload);
  }).catch((e: unknown) => {
    // No event channel: the list still loads and follows host changes, and a start's own channel still reports.
    useTunnels.setState({ error: `Tunnel updates are unavailable: ${errText(e)}` });
    return null;
  });
  return () => void un.then((f) => f?.());
}

const setFailed = (r: TunnelDto, msg: string | null) =>
  useTunnels.setState((s) => {
    const failed = { ...s.failed };
    if (msg) failed[rowKey(r)] = msg;
    else delete failed[rowKey(r)];
    return { failed };
  });

/** Start, Retry: a non-loopback listener asks first (the confirm dialog sends `allowPublic`). */
export async function startTunnel(r: TunnelDto, allowPublic = false) {
  if (!isLoopback(r.bind_addr) && !allowPublic) return void useTunnels.setState({ confirm: r });
  const ch = new Channel<TunnelStatus>();
  // Checked all the same: the payload crossed IPC.
  ch.onmessage = (s: unknown) => void (isTunnelStatus(s) && apply(s));
  setFailed(r, null);
  try {
    await commands.startTunnel(r.id, r.host_id, allowPublic, ch);
  } catch (e) {
    setFailed(r, errText(e));
  }
}

export async function stopTunnel(r: TunnelDto) {
  if (!r.run_id) return;
  try {
    await commands.stopTunnel(r.run_id);
  } catch (e) {
    setFailed(r, errText(e));
  }
  await refresh();
}

/** Running tunnels per host id, for the host rows and the rail. */
export const runningByHost = (rows: readonly TunnelDto[]) => {
  const out: Record<string, number> = {};
  for (const r of rows) if (r.host_id && r.state === "up") out[r.host_id] = (out[r.host_id] ?? 0) + 1;
  return out;
};

/** "localhost:15432 → 127.0.0.1:5432", as on the boards; a remote forward listens on its host ("db-1:9000 → …"). */
export function specText(r: TunnelDto) {
  const port = r.bound_port ?? r.bind_port;
  const at =
    r.kind === "remote" ? (r.through_host ?? r.bind_addr) : isLoopback(r.bind_addr) ? "localhost" : r.bind_addr;
  const from = `${at}:${port}`;
  return r.kind === "dynamic" ? from : `${from} → ${r.target_host ?? ""}:${r.target_port ?? ""}`;
}

export const KIND_LABEL = { local: "Local", remote: "Remote", dynamic: "SOCKS" } as const;

/** "up 2h 14m", or "up 14m" under an hour (board 7); `since` and `now` in seconds. */
export function uptime(since: number, now: number) {
  const m = Math.max(0, Math.floor((now - since) / 60));
  return m >= 60 ? `up ${Math.floor(m / 60)}h ${m % 60}m` : `up ${m}m`;
}

/** 1536 → "1.5 KB". */
export function bytes(n: number) {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1000 && i < units.length - 1) {
    n /= 1000;
    i++;
  }
  return `${i === 0 ? n : n < 10 ? n.toFixed(1) : Math.round(n)} ${units[i]}`;
}
