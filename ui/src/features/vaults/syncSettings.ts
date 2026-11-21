import { create } from "zustand";
import { commands, type SyncSettings } from "../../bindings";

/** The device's sync settings (Settings › Vaults). The backend keeps them in memory only, so they are pushed at startup
 * and on every change. */
export const SYNC_KEY = "hopkeel.sync.v1";
export const INTERVALS: readonly number[] = [1, 5, 15, 60];
const DEFAULTS: SyncSettings = { interval_min: 5, on_focus: true };

function read(): SyncSettings {
  try {
    const raw = localStorage.getItem(SYNC_KEY);
    const p: unknown = raw ? JSON.parse(raw) : null;
    if (typeof p !== "object" || p === null) return DEFAULTS;
    const r = p as Record<string, unknown>; // why: narrowed to an object just above; fields are checked below
    return {
      interval_min:
        typeof r.interval_min === "number" && INTERVALS.includes(r.interval_min)
          ? r.interval_min
          : DEFAULTS.interval_min,
      on_focus: typeof r.on_focus === "boolean" ? r.on_focus : DEFAULTS.on_focus,
    };
  } catch {
    return DEFAULTS;
  }
}
export const useSyncSettings = create<SyncSettings>(() => read());

export function setSyncSettings(patch: Partial<SyncSettings>) {
  useSyncSettings.setState(patch);
  const { interval_min, on_focus } = useSyncSettings.getState();
  try {
    localStorage.setItem(SYNC_KEY, JSON.stringify({ interval_min, on_focus }));
  } catch {
    /* not persisted */
  }
}

const push = () => {
  const { interval_min, on_focus } = useSyncSettings.getState();
  void commands.putSyncSettings({ interval_min, on_focus }).catch(() => {});
};
/** Hands the settings to the backend now and after each change; returns the unsubscribe. */
export function pushSyncSettings() {
  push();
  return useSyncSettings.subscribe(push);
}
