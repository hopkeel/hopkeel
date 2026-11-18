import { create } from "zustand";
import { setActive } from "./ui";
import type { ChainProgressDto, MismatchDetails, SessionEvent, TerminalForm } from "../bindings";

export type Target = { hostId: string | null; quick: string | null };
export type SessionError = { kind: string; message: string; details?: MismatchDetails | null };
export type Session = {
  title: string;
  hostId: string | null;
  target: Target;
  state: "connecting" | "up" | "closed";
  progress: ChainProgressDto[];
  reason: string | null;
  error: SessionError | null;
  /** Bumped by reconnect(); useSession re-runs connect when it changes. */
  attempt: number;
  warnings: string[];
  /** The host's resolved terminal settings, as returned by the last successful connect. */
  terminal: TerminalForm | null;
};

type Store = {
  sessions: Record<string, Session>;
  open: (target: { hostId?: string | null; quick?: string | null }, title?: string) => string;
  close: (id: string) => void;
  reconnect: (id: string) => void;
  /** `attempt`, when given, must match the session's current attempt or the event is dropped (stale channel). */
  applyEvent: (id: string, ev: SessionEvent, attempt?: number) => void;
  markUp: (id: string, terminal?: TerminalForm | null) => void;
  fail: (id: string, err: SessionError) => void;
};

const patch = (s: Store, id: string, f: (x: Session) => Partial<Session>) =>
  s.sessions[id] ? { sessions: { ...s.sessions, [id]: { ...s.sessions[id], ...f(s.sessions[id]) } } } : s;

export const useSessions = create<Store>((set) => ({
  sessions: {},
  open: (t, title) => {
    const id = crypto.randomUUID();
    const target = { hostId: t.hostId ?? null, quick: t.quick ?? null };
    set((s) => ({
      sessions: {
        ...s.sessions,
        [id]: {
          title: title ?? target.quick ?? target.hostId ?? "Session",
          hostId: target.hostId,
          target,
          state: "connecting",
          progress: [],
          reason: null,
          error: null,
          attempt: 0,
          warnings: [],
          terminal: null,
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
  reconnect: (id) =>
    set((s) =>
      patch(s, id, (x) => ({
        state: "connecting",
        progress: [],
        reason: null,
        error: null,
        warnings: [],
        attempt: x.attempt + 1,
      })),
    ),
  fail: (id, error) => set((s) => patch(s, id, () => ({ state: "closed", error }))),
  markUp: (id, terminal = null) =>
    set((s) => patch(s, id, (x) => (x.state === "connecting" ? { state: "up", terminal } : { terminal }))),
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
          case "Exit":
            return x.state === "closed"
              ? {}
              : { state: "closed", reason: ev.data == null ? "Session ended" : `Exited with status ${ev.data}` };
          // Closed can arrive twice (close racing a server close): first one wins.
          case "Closed":
            return x.state === "closed" ? {} : { state: "closed", reason: ev.data ?? null };
        }
      }),
    ),
}));

/** Wording for a hop's state, shared by the connecting view and the rail. */
export const HOP_LABEL = { Connecting: "Connecting", Authenticating: "Authenticating", Up: "Connected" } as const;
