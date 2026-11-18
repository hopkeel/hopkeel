import { create } from "zustand";
import type { ChainProgressDto, SessionEvent } from "../bindings";

export type Target = { hostId: string | null; quick: string | null };
export type SessionError = { kind: string; message: string };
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
};

type Store = {
  sessions: Record<string, Session>;
  open: (target: { hostId?: string | null; quick?: string | null }, title?: string) => string;
  close: (id: string) => void;
  reconnect: (id: string) => void;
  applyEvent: (id: string, ev: SessionEvent) => void;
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
        [id]: { title: title ?? target.quick ?? target.hostId ?? "Session", hostId: target.hostId, target, state: "connecting", progress: [], reason: null, error: null, attempt: 0, warnings: [] },
      },
    }));
    return id;
  },
  // The backend session itself is closed by useSession's cleanup when the view unmounts.
  close: (id) => set((s) => { const { [id]: _, ...rest } = s.sessions; return { sessions: rest }; }),
  reconnect: (id) => set((s) => patch(s, id, (x) => ({ state: "connecting", progress: [], reason: null, error: null, warnings: [], attempt: x.attempt + 1 }))),
  fail: (id, error) => set((s) => patch(s, id, () => ({ state: "closed", error }))),
  applyEvent: (id, ev) =>
    set((s) =>
      patch(s, id, (x) => {
        switch (ev.type) {
          case "Progress": {
            const progress = [...x.progress.filter((p) => p.hop_index !== ev.data.hop_index), ev.data].sort((a, b) => a.hop_index - b.hop_index);
            const up = progress.length > 0 && progress.every((p) => p.state.type === "Up");
            return { progress, state: x.state === "connecting" && up ? "up" : x.state };
          }
          case "Warning": return { warnings: [...x.warnings, ev.data] };
          case "Exit": return x.state === "closed" ? {} : { state: "closed", reason: ev.data == null ? "Session ended" : `Exited with status ${ev.data}` };
          // Closed can arrive twice (close racing a server close): first one wins.
          case "Closed": return x.state === "closed" ? {} : { state: "closed", reason: ev.data ?? null };
        }
      }),
    ),
}));
