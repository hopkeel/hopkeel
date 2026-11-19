import { create } from "zustand";
import { useHosts } from "./hosts";
import { setActive } from "./ui";
import type { ChainProgressDto, MismatchDetails, OsInfoDto, SessionEvent } from "../bindings";

/** One connection-log line as the core sends it (sanitised, never secret). */
export type LogEntry = Extract<SessionEvent, { type: "Log" }>["data"];
/** Lines kept per attempt; the core caps at the same count. */
export const LOG_MAX = 500;

/** local: the built-in "This device" host, a shell on this machine (no host id, no quick target). */
export type Target = { hostId: string | null; quick: string | null; local?: boolean };
/** The local terminal's tab title and row name. */
export const LOCAL_TITLE = "This device";
export type SessionError = { kind: string; message: string; details?: MismatchDetails | null };
export type Session = {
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
  /** Pinned tabs sit first, have no close, and always reopen on launch. */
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
};
export type Restored = { target: Target; title: string; pinned: boolean };

type Store = {
  sessions: Record<string, Session>;
  open: (target: { hostId?: string | null; quick?: string | null; local?: boolean }, title?: string) => string;
  close: (id: string) => void;
  /** Adds restored tabs as idle sessions, in order, without connecting or taking focus; returns their ids. */
  restore: (tabs: readonly Restored[]) => string[];
  setPinned: (id: string, pinned: boolean) => void;
  setLogOpen: (id: string, open: boolean) => void;
  reconnect: (id: string) => void;
  /** `attempt`, when given, must match the session's current attempt or the event is dropped (stale channel). */
  applyEvent: (id: string, ev: SessionEvent, attempt?: number) => void;
  markUp: (id: string) => void;
  fail: (id: string, err: SessionError) => void;
};

const patch = (s: Store, id: string, f: (x: Session) => Partial<Session>) =>
  s.sessions[id] ? { sessions: { ...s.sessions, [id]: { ...s.sessions[id], ...f(s.sessions[id]) } } } : s;

const hostTheme = (hostId: string | null) =>
  (hostId && useHosts.getState().hosts.find((h) => h.id === hostId)?.terminal?.theme) || null;

/** The user cancelled a prompt: a password, key passphrase or keyboard-interactive prompt, or an unknown host key. */
const isCancel = (e: SessionError) => e.kind === "Cancelled" || e.kind === "HostKeyRejected";

export const useSessions = create<Store>((set) => ({
  sessions: {},
  open: (t, title) => {
    const id = crypto.randomUUID();
    const target: Target = t.local
      ? { hostId: null, quick: null, local: true }
      : { hostId: t.hostId ?? null, quick: t.quick ?? null };
    set((s) => ({
      sessions: {
        ...s.sessions,
        [id]: {
          title: title ?? (target.local ? LOCAL_TITLE : (target.quick ?? target.hostId ?? "Session")),
          hostId: target.hostId,
          target,
          state: "connecting",
          progress: [],
          reason: null,
          error: null,
          attempt: 0,
          warnings: [],
          pinned: false,
          restored: false,
          termTheme: hostTheme(target.hostId),
          os: null,
          log: [],
          logStart: 0,
          logOpen: false,
        },
      },
    }));
    // A newly opened session takes focus.
    setActive(id);
    return id;
  },
  // The backend session itself is closed by useSession's cleanup when the view unmounts.
  close: (id) =>
    set((s) => {
      const { [id]: _, ...rest } = s.sessions;
      return { sessions: rest };
    }),
  restore: (tabs) => {
    const added = tabs.map((t) => ({
      id: crypto.randomUUID(),
      s: {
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
      } satisfies Session,
    }));
    set((s) => ({ sessions: { ...s.sessions, ...Object.fromEntries(added.map((a) => [a.id, a.s])) } }));
    return added.map((a) => a.id);
  },
  setPinned: (id, pinned) => set((s) => patch(s, id, () => ({ pinned }))),
  setLogOpen: (id, logOpen) => set((s) => patch(s, id, () => ({ logOpen }))),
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
        attempt: x.attempt + 1,
      })),
    ),
  fail: (id, error) =>
    set((s) =>
      patch(s, id, (x) =>
        x.restored && isCancel(error) ? { state: "idle", progress: [], error: null } : { state: "closed", error },
      ),
    ),
  markUp: (id) => set((s) => patch(s, id, (x) => (x.state === "connecting" ? { state: "up", restored: false } : {}))),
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
          case "OsDetected":
            return { os: ev.data };
          case "Log":
            if (x.log.length >= LOG_MAX) return {};
            return { log: [...x.log, ev.data], logStart: x.logStart || Date.now() - ev.data.at_ms };
          case "Exit":
            return x.state === "closed" || x.state === "idle"
              ? {}
              : { state: "closed", reason: ev.data == null ? "Session ended" : `Exited with status ${ev.data}` };
          // Closed can arrive twice (close racing a server close): first one wins.
          case "Closed":
            return x.state === "closed" || x.state === "idle" ? {} : { state: "closed", reason: ev.data ?? null };
        }
      }),
    ),
}));

/** Wording for a hop's state, shared by the connecting view and the rail. */
export const HOP_LABEL = { Connecting: "Connecting", Authenticating: "Authenticating", Up: "Connected" } as const;
