// Per-tab choices of a remote desktop session, for this app run only: capture the keyboard (on by default), mute its
// sound, whether the tab is in its one automatic reconnect, when it last made one, the note it shows, and which tab
// (at most one) is in full screen.
import { create } from "zustand";

/** The brief note over a display: the capture hint, or that the keys are back with the app. */
export type RemoteNote = "hint" | "released" | null;

type TabState = {
  capture: Readonly<Record<string, boolean>>;
  muted: Readonly<Record<string, boolean>>;
  reconnecting: Readonly<Record<string, boolean>>;
  /** When the tab last reconnected by itself (ms): the next drop is retried only a minute after (M3b review I1). */
  retriedAt: Readonly<Record<string, number>>;
  notes: Readonly<Record<string, RemoteNote>>;
  fullscreen: string | null;
  /** The window holds an OS-level keyboard grab: the system's own shortcuts reach the desktop too. */
  osGrab: boolean;
};

export const useRemoteTabs = create<TabState>(() => ({
  capture: {},
  muted: {},
  reconnecting: {},
  retriedAt: {},
  notes: {},
  fullscreen: null,
  osGrab: false,
}));

export const captureOf = (s: TabState, id: string) => s.capture[id] ?? true;
export const mutedOf = (s: TabState, id: string) => s.muted[id] ?? false;
export const noteOf = (s: TabState, id: string) => s.notes[id] ?? null;

const put = <K extends "capture" | "muted" | "reconnecting">(key: K, id: string, v: boolean) =>
  useRemoteTabs.setState((s) => ({ [key]: { ...s[key], [id]: v } }));
export const setCapture = (id: string, on: boolean) => put("capture", id, on);
export const setMuted = (id: string, on: boolean) => put("muted", id, on);
export const setReconnecting = (id: string, on: boolean) => put("reconnecting", id, on);
export const setNote = (id: string, note: RemoteNote) =>
  useRemoteTabs.setState((s) => ({ notes: { ...s.notes, [id]: note } }));
export const setRetriedAt = (id: string, at: number | null) =>
  useRemoteTabs.setState((s) => {
    const { [id]: _, ...rest } = s.retriedAt;
    return { retriedAt: at === null ? rest : { ...rest, [id]: at } };
  });
