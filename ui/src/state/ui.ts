import { create } from "zustand";

export type EditorKind = "host" | "identity" | "import";
type Store = {
  /** Set by the palette; the owning view opens the editor and clears it. */
  editor: { kind: EditorKind } | null;
  /** The active tab id, mirrored from Shell so commands can act on it. */
  active: string;
  /** Registered by App; returns the UI to the unlock screen. */
  onLocked: () => void;
  /** Bumped on lock so views can drop transient state (pending prompts). */
  locks: number;
  /** Details sidebar open; remembered per device. */
  detailsOpen: boolean;
};

const DETAILS_KEY = "hopline.details.open";
const readOpen = () => { try { return localStorage.getItem(DETAILS_KEY) !== "0"; } catch { return true; } };

export const useUi = create<Store>(() => ({ editor: null, active: "hosts", onLocked: () => {}, locks: 0, detailsOpen: readOpen() }));
export const toggleDetails = () => {
  const detailsOpen = !useUi.getState().detailsOpen;
  useUi.setState({ detailsOpen });
  try { localStorage.setItem(DETAILS_KEY, detailsOpen ? "1" : "0"); } catch { /* not persisted */ }
};
export const openEditor = (kind: EditorKind) => useUi.setState({ editor: { kind } });
