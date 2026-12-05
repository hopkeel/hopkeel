// Per-tab choices of a remote desktop session, for this app run only: capture the keyboard (on by default), mute its
// sound, whether the tab is in its one automatic reconnect, and when it last made one.
import { create } from "zustand";

type TabState = {
  capture: Readonly<Record<string, boolean>>;
  muted: Readonly<Record<string, boolean>>;
  reconnecting: Readonly<Record<string, boolean>>;
  /** When the tab last reconnected by itself (ms): the next drop is retried only a minute after (M3b review I1). */
  retriedAt: Readonly<Record<string, number>>;
};

export const useRemoteTabs = create<TabState>(() => ({ capture: {}, muted: {}, reconnecting: {}, retriedAt: {} }));

export const captureOf = (s: TabState, id: string) => s.capture[id] ?? true;
export const mutedOf = (s: TabState, id: string) => s.muted[id] ?? false;

const put = (key: keyof TabState, id: string, v: boolean) =>
  useRemoteTabs.setState((s) => ({ [key]: { ...s[key], [id]: v } }));
export const setCapture = (id: string, on: boolean) => put("capture", id, on);
export const setMuted = (id: string, on: boolean) => put("muted", id, on);
export const setReconnecting = (id: string, on: boolean) => put("reconnecting", id, on);
export const setRetriedAt = (id: string, at: number | null) =>
  useRemoteTabs.setState((s) => {
    const { [id]: _, ...rest } = s.retriedAt;
    return { retriedAt: at === null ? rest : { ...rest, [id]: at } };
  });
