import { create } from "zustand";

/** "tunnels": a host's settings at its Tunnels section. */
export type EditorKind = "host" | "identity" | "import" | "tunnels" | "export";
type Store = {
  /** The active tab id: Shell renders it (falling back to Hosts), commands act on it. */
  active: string;
  /** Registered by Shell; closes a tab exactly like Ctrl+W (Hosts never closes, focus returns to Hosts). */
  closeTab: (id: string) => void;
  /** Registered by Shell; opens (or shows) a tool tab such as Settings. */
  openTool: (id: string) => void;
  /** Registered by App; returns the UI to the unlock screen. */
  onLocked: () => void;
  /** Bumped on lock so views can drop transient state (pending prompts). */
  locks: number;
  /** Rail open; remembered per device. */
  railOpen: boolean;
  /** Id of the tab whose rail has its Cards… checklist open (several rails stay mounted, only one may show it). */
  cardsOpen: string | null;
  /** A Settings section asked for from elsewhere; Settings shows and focuses it, then clears this. */
  settingsFocus: "local" | "passphrase" | "extensions" | null;
  /** The extension whose page Settings › Extensions should open (a card's "Extension settings…"). */
  extensionFocus: string | null;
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
  active: "hosts",
  closeTab: () => {},
  openTool: () => {},
  onLocked: () => {},
  locks: 0,
  railOpen: readOpen(),
  cardsOpen: null,
  settingsFocus: null,
  extensionFocus: null,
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
/** Opens Settings at Extensions (the rail's Extensions… and Extension settings…). */
export const openExtensionSettings = (extensionId: string | null = null) => {
  useUi.setState({ settingsFocus: "extensions", extensionFocus: extensionId, cardsOpen: null });
  useUi.getState().openTool("tool:settings");
};
/** After a lock: every session tab is gone, so drop ids that pointed at them, and let views drop pending prompts. */
export const resetOnLock = () => useUi.setState((s) => ({ active: "hosts", cardsOpen: null, locks: s.locks + 1 }));
export const setActive = (active: string) => useUi.setState({ active });

/** `id`: an existing entity to edit (the host editor), else a new one. */
type EditorOpener = (kind: EditorKind, id?: string) => void;
const editorOpeners = new Set<EditorOpener>();
/** Views that own an editor (and Shell, which shows the right tab) register here; returns the unregister. */
export const onOpenEditor = (f: EditorOpener) => {
  editorOpeners.add(f);
  return () => void editorOpeners.delete(f);
};
/** Called by the palette: each registered view opens its editor directly, no store round trip. */
export const openEditor = (kind: EditorKind, id?: string) => editorOpeners.forEach((f) => f(kind, id));
