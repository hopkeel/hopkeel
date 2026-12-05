import { create } from "zustand";
import { useHosts } from "./hosts";
import { setActive } from "./ui";
import { cleanTitle, isHostEcho } from "../features/terminal/programTitle";
import type { ChainProgressDto, MismatchDetails, OsInfoDto, SessionEvent, SignInNote } from "../bindings";

/** One connection-log line as the core sends it (sanitised, never secret). */
export type LogEntry = Extract<SessionEvent, { type: "Log" }>["data"];
/** Lines kept per attempt; the core caps at the same count. */
export const LOG_MAX = 500;

/** A connection on a remote desktop server (M3b): which server, and the connection as the server names it. */
export type RemoteTarget = {
  serverId: string;
  /** The server's name in Settings › Remote desktop, for the hover card and the tab's second line. */
  serverName: string;
  dataSource: string;
  connectionId: string;
  /** `rdp`, `vnc`, `ssh` or the server's own word. */
  protocol: string;
};
/**
 * local: the built-in "This device" host, a shell on this machine (no host id, no quick target). remote: a remote
 * desktop session through a server (no host id, no quick target, never a backend SSH session).
 */
export type Target = { hostId: string | null; quick: string | null; local?: boolean; remote?: RemoteTarget };
/** The local terminal's tab title and row name. */
export const LOCAL_TITLE = "This device";
export type SessionError = { kind: string; message: string; details?: MismatchDetails | null };
export type Session = {
  /** The tab this session is a pane of: the id of the session the tab opened with, kept after that pane closes. */
  tab: string;
  title: string;
  hostId: string | null;
  target: Target;
  /** idle: restored from the last run, not connected and not connecting (reconnect() starts it). */
  state: "idle" | "connecting" | "up" | "closed";
  progress: ChainProgressDto[];
  reason: string | null;
  error: SessionError | null;
  /** Bumped by reconnect(); useSession re-runs connect when it changes. */
  attempt: number;
  warnings: string[];
  /** Pinned tabs sit first, have no close, and always reopen on launch. A tab property: every pane of a tab carries it. */
  pinned: boolean;
  /** Restored and never up yet: a prompt cancelled on its connect returns it to idle rather than closed. */
  restored: boolean;
  /** The host's resolved terminal theme, taken when the tab opens like its other terminal settings (null: none). */
  termTheme: string | null;
  /** The remote OS this session detected (a saved host's last detection is in the OS cache). */
  os: OsInfoDto | null;
  /** This attempt's connection log, in memory only; reconnect() starts a new one. */
  log: LogEntry[];
  /** Wall-clock ms the attempt started, taken from its first log line (0: no line yet). */
  logStart: number;
  /** The connection-log panel is open on this tab. */
  logOpen: boolean;
  /** The running program's title (OSC 0/2): sanitised, never a host echo, cleared when the session ends. Never saved. */
  oscTitle: string | null;
  /** Local terminal only: the foreground program's name when it is not the shell. Never saved. */
  foreground: string | null;
  /** The backend session id while connected (the tab id is not it); features that reuse the tab's SSH route pass it. */
  backendId: string | null;
  /** An up session the server closed (a Closed event, not the shell's own Exit); only such a drop may auto-reconnect. */
  dropped: boolean;
  /** Auto-reconnect: try `n` (1-based) fires at `at` (ms); `at` 0 means it gave up after `n` tries. Owned by reconnect.ts. */
  retry: { n: number; at: number } | null;
  /**
   * The live session dropped: the index of the hop it lost (first hop 0; null: no hop to blame, e.g. the server closed
   * the channel). Kept through the retries that follow, so their views can mark it; cleared once up again.
   */
  lost: { hop: number | null } | null;
  /** Written once after the first output, then dropped (ruling P2: Docker's Open shell). Never saved. */
  initialInput?: string;
  /** Save output (P96): the file this session's output is being written to; cleared when the session ends. */
  saving?: string | null;
  /** This attempt's quiet sign-in retry, one line each (never a value); reconnect() starts again. */
  signin?: readonly SignInNote[];
};
export type Restored = { target: Target; title: string; pinned: boolean };

type Store = {
  sessions: Record<string, Session>;
  /** With `tab`, the session is a new pane of that tab and the active tab stays as it is. */
  open: (
    target: { hostId?: string | null; quick?: string | null; local?: boolean; remote?: RemoteTarget },
    title?: string,
    tab?: string,
    opts?: { initialInput?: string },
  ) => string;
  /** Drops the session's initial input once it has been written. */
  clearInitialInput: (id: string) => void;
  close: (id: string) => void;
  /** Closes every pane (session) of a tab. */
  closeTab: (tab: string) => void;
  /** Adds restored tabs as idle sessions, in order, without connecting or taking focus; returns their ids. */
  restore: (tabs: readonly Restored[]) => string[];
  /** Pins or unpins a tab (all of its panes). */
  setPinned: (tab: string, pinned: boolean) => void;
  setLogOpen: (id: string, open: boolean) => void;
  /** Save output started (`path`) or stopped (null). */
  setSaving: (id: string, path: string | null) => void;
  reconnect: (id: string) => void;
  /** Abandons a dialing attempt: closed, with a new attempt number so its late events and result are dropped. */
  abandon: (id: string) => void;
  /** `attempt`, when given, must match the session's current attempt or the event is dropped (stale channel). */
  applyEvent: (id: string, ev: SessionEvent, attempt?: number) => void;
  /** A title the terminal's program set (untrusted); dropped while the session is not running. */
  setOscTitle: (id: string, raw: string) => void;
  /** The connect resolved: the session is up; `backendId` is its backend SSH session id (null: a remote desktop). */
  markUp: (id: string, backendId: string | null) => void;
  setRetry: (id: string, retry: Session["retry"]) => void;
  fail: (id: string, err: SessionError) => void;
};

const patch = (s: Store, id: string, f: (x: Session) => Partial<Session>) =>
  s.sessions[id] ? { sessions: { ...s.sessions, [id]: { ...s.sessions[id], ...f(s.sessions[id]) } } } : s;

const hostTheme = (hostId: string | null) =>
  (hostId && useHosts.getState().hosts.find((h) => h.id === hostId)?.terminal?.theme) || null;

/** No program title, foreground name, backend id, retry state or output save: a fresh, ended or reconnecting session
 * (the backend ends a save with its session). */
const NO_TITLE = {
  oscTitle: null,
  foreground: null,
  backendId: null,
  dropped: false,
  retry: null,
  saving: null,
} as const;
/** A foreground name is at most this long (the core caps it too). */
const FOREGROUND_MAX = 32;
const running = (x: Session) => x.state === "up" || x.state === "connecting";

/** The user cancelled a prompt: a password, key passphrase or keyboard-interactive prompt, or an unknown host key. */
const isCancel = (e: SessionError) => e.kind === "Cancelled" || e.kind === "HostKeyRejected";

export const useSessions = create<Store>((set) => ({
  sessions: {},
  open: (t, title, tab, opts) => {
    const id = crypto.randomUUID();
    const target: Target = t.local
      ? { hostId: null, quick: null, local: true }
      : t.remote
        ? { hostId: null, quick: null, remote: t.remote }
        : { hostId: t.hostId ?? null, quick: t.quick ?? null };
    set((s) => ({
      sessions: {
        ...s.sessions,
        [id]: {
          tab: tab ?? id,
          title: title ?? (target.local ? LOCAL_TITLE : (target.quick ?? target.hostId ?? "Session")),
          hostId: target.hostId,
          target,
          state: "connecting",
          progress: [],
          reason: null,
          error: null,
          attempt: 0,
          warnings: [],
          pinned: tab !== undefined && isTabPinned(s.sessions, tab),
          restored: false,
          termTheme: hostTheme(target.hostId),
          os: null,
          log: [],
          logStart: 0,
          logOpen: false,
          lost: null,
          ...NO_TITLE,
          ...(opts?.initialInput ? { initialInput: opts.initialInput } : {}),
        },
      },
    }));
    // A newly opened tab takes focus; a new pane leaves the active tab as it is.
    if (tab === undefined) setActive(id);
    return id;
  },
  clearInitialInput: (id) => set((s) => patch(s, id, () => ({ initialInput: undefined }))),
  // The backend session itself is closed by useSession's cleanup when the view unmounts.
  close: (id) =>
    set((s) => {
      const gone = s.sessions[id];
      if (!gone) return s;
      // A tab's place in the strip is its first session's: the tab's next pane takes the closed one's slot.
      const mates = Object.keys(s.sessions).filter((k) => s.sessions[k]?.tab === gone.tab);
      const next = mates[0] === id ? mates[1] : undefined;
      const moved = next ? s.sessions[next] : undefined;
      const entries = Object.entries(s.sessions).flatMap(([k, x]): [string, Session][] => {
        if (k === next) return [];
        if (k !== id) return [[k, x]];
        return next && moved ? [[next, moved]] : [];
      });
      return { sessions: Object.fromEntries(entries) };
    }),
  closeTab: (tab) =>
    set((s) => ({ sessions: Object.fromEntries(Object.entries(s.sessions).filter(([, x]) => x.tab !== tab)) })),
  restore: (tabs) => {
    const added = tabs.map((t) => {
      const id = crypto.randomUUID();
      return {
        id,
        s: {
          tab: id,
          title: t.title,
          hostId: t.target.hostId,
          target: t.target,
          state: "idle",
          progress: [],
          reason: null,
          error: null,
          attempt: 0,
          warnings: [],
          pinned: t.pinned,
          restored: true,
          termTheme: hostTheme(t.target.hostId),
          os: null,
          log: [],
          logStart: 0,
          logOpen: false,
          lost: null,
          ...NO_TITLE,
        } satisfies Session,
      };
    });
    set((s) => ({ sessions: { ...s.sessions, ...Object.fromEntries(added.map((a) => [a.id, a.s])) } }));
    return added.map((a) => a.id);
  },
  setPinned: (tab, pinned) =>
    set((s) => ({
      sessions: Object.fromEntries(
        Object.entries(s.sessions).map(([id, x]) => [id, x.tab === tab ? { ...x, pinned } : x]),
      ),
    })),
  setLogOpen: (id, logOpen) => set((s) => patch(s, id, () => ({ logOpen }))),
  setSaving: (id, saving) => set((s) => patch(s, id, () => ({ saving }))),
  reconnect: (id) =>
    set((s) =>
      patch(s, id, (x) => ({
        state: "connecting",
        progress: [],
        reason: null,
        error: null,
        warnings: [],
        log: [],
        logStart: 0,
        signin: [],
        attempt: x.attempt + 1,
        ...NO_TITLE,
        // The try number stays on screen while the try dials; reconnect.ts clears it for a manual reconnect.
        retry: x.retry,
      })),
    ),
  abandon: (id) =>
    set((s) =>
      patch(s, id, (x) =>
        x.state === "connecting" ? { state: "closed", progress: [], attempt: x.attempt + 1, ...NO_TITLE } : {},
      ),
    ),
  fail: (id, error) =>
    set((s) =>
      patch(s, id, (x) =>
        x.restored && isCancel(error)
          ? { state: "idle", progress: [], error: null, ...NO_TITLE }
          : { state: "closed", error, ...NO_TITLE },
      ),
    ),
  markUp: (id, backendId) =>
    set((s) =>
      patch(s, id, (x) => (x.state === "connecting" ? { state: "up", restored: false, backendId, lost: null } : {})),
    ),
  setRetry: (id, retry) => set((s) => patch(s, id, () => ({ retry }))),
  applyEvent: (id, ev, attempt) =>
    set((s) =>
      patch(s, id, (x) => {
        if (attempt !== undefined && attempt !== x.attempt) return {};
        switch (ev.type) {
          case "Progress": {
            const progress = [...x.progress.filter((p) => p.hop_index !== ev.data.hop_index), ev.data].sort(
              (a, b) => a.hop_index - b.hop_index,
            );
            return { progress };
          }
          case "Warning":
            return { warnings: [...x.warnings, ev.data] };
          case "SaveStopped":
            return { saving: null, warnings: [...x.warnings, ev.data] };
          case "SignIn":
            return { signin: [...(x.signin ?? []), ev.data] };
          case "OsDetected":
            return { os: ev.data };
          case "Log":
            if (x.log.length >= LOG_MAX) return {};
            return { log: [...x.log, ev.data], logStart: x.logStart || Date.now() - ev.data.at_ms };
          // Only the local terminal sends it. There, a new foreground program means the one that set the title may be gone.
          case "Foreground":
            if (!running(x)) return {};
            return {
              foreground: (ev.data.name && cleanTitle(ev.data.name, FOREGROUND_MAX)) || null,
              ...(x.target.local ? { oscTitle: null } : {}),
            };
          case "Exit":
            return x.state === "closed" || x.state === "idle"
              ? {}
              : {
                  state: "closed",
                  reason: ev.data == null ? "Session ended" : `Exited with status ${ev.data}`,
                  ...NO_TITLE,
                };
          // Closed can arrive twice (close racing a server close): first one wins.
          case "Closed": {
            if (x.state === "closed" || x.state === "idle") return {};
            return {
              state: "closed",
              reason: ev.data?.reason ?? null,
              ...NO_TITLE,
              dropped: x.state === "up",
              ...(x.state === "up" ? { lost: { hop: ev.data?.hop ?? null } } : {}),
            };
          }
        }
      }),
    ),
  setOscTitle: (id, raw) =>
    set((s) => {
      const x = s.sessions[id];
      if (!x || !running(x)) return s;
      const host = x.hostId ? useHosts.getState().hosts.find((h) => h.id === x.hostId) : undefined;
      const t = cleanTitle(raw);
      const oscTitle = t && !isHostEcho(t, [x.title, host?.label ?? "", host?.hostname ?? ""]) ? t : null;
      // Prompts re-send the same title on every command: no new state, no re-render.
      return oscTitle === x.oscTitle ? s : patch(s, id, () => ({ oscTitle }));
    }),
}));

type Sessions = Readonly<Record<string, Pick<Session, "tab" | "pinned">>>;
/** The tab ids, in opening order (a tab's place is that of its first session still open). */
export const tabIds = (sessions: Sessions) => [...new Set(Object.values(sessions).map((x) => x.tab))];
/** A tab's session ids, in opening order. */
export const tabSessions = (sessions: Sessions, tab: string) =>
  Object.keys(sessions).filter((id) => sessions[id]?.tab === tab);
export const hasTab = (sessions: Sessions, tab: string) => Object.values(sessions).some((x) => x.tab === tab);
export const isTabPinned = (sessions: Sessions, tab: string) =>
  Object.values(sessions).some((x) => x.tab === tab && x.pinned);

/** Wording for a hop's state, shared by the connecting view and the rail. */
export const HOP_LABEL = { Connecting: "Connecting", Authenticating: "Authenticating", Up: "Connected" } as const;
