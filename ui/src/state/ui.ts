import { create } from "zustand";

export type EditorKind = "host" | "identity" | "import";
type Store = {
  /** Set by the palette; the owning view opens the editor and clears it. */
  editor: { kind: EditorKind } | null;
  /** The active tab id, mirrored from Shell so commands can act on it. */
  active: string;
  /** Registered by Shell; closes a tab exactly like Ctrl+W (Hosts never closes, focus returns to Hosts). */
  closeTab: (id: string) => void;
  /** Registered by App; returns the UI to the unlock screen. */
  onLocked: () => void;
  /** Bumped on lock so views can drop transient state (pending prompts). */
  locks: number;
  /** Rail open; remembered per device. */
  railOpen: boolean;
  /** Id of the tab whose rail has its Cards… checklist open (several rails stay mounted, only one may show it). */
  cardsOpen: string | null;
};

const RAIL_KEY = "hopline.rail.open";
const OLD_KEY = "hopline.details.open";
const readOpen = () => {
  try {
    let v = localStorage.getItem(RAIL_KEY);
    const old = localStorage.getItem(OLD_KEY);
    if (v == null && old != null) {
      v = old;
      localStorage.setItem(RAIL_KEY, old);
    }
    if (old != null) localStorage.removeItem(OLD_KEY);
    return v !== "0";
  } catch {
    return true;
  }
};

export const useUi = create<Store>(() => ({
  editor: null,
  active: "hosts",
  closeTab: () => {},
  onLocked: () => {},
  locks: 0,
  railOpen: readOpen(),
  cardsOpen: null,
}));
export const toggleRail = () => {
  const railOpen = !useUi.getState().railOpen;
  useUi.setState({ railOpen });
  try {
    localStorage.setItem(RAIL_KEY, railOpen ? "1" : "0");
  } catch {
    /* not persisted */
  }
};
export const setCardsOpen = (cardsOpen: string | null) => useUi.setState({ cardsOpen });
/** Opens the rail if needed, then the Cards… checklist of the active tab. */
export const showCards = () => {
  if (!useUi.getState().railOpen) toggleRail();
  setCardsOpen(useUi.getState().active);
};
export const openEditor = (kind: EditorKind) => useUi.setState({ editor: { kind } });
