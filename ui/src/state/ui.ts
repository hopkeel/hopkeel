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
  /** The editor open in the side flyover (one for the whole window: it stays open across tab switches). */
  editor: EditorTarget | null;
  /** Bumped on every open, so a new target remounts the editor with fresh state. */
  editorSeq: number;
  /** The open editor's name while it has unsaved changes (for the discard prompt); null when clean. */
  editorDirty: string | null;
  /** The discard prompt is up; `next` is what opens after Discard (null: just close). */
  discardAsk: { next: EditorTarget | null } | null;
  /** Flyover width in px; per session, never persisted. */
  flyoverWidth: number;
};

/** What the flyover edits. `folder` is snapshotted at open, so browsing the list does not reload the form. */
export type EditorTarget =
  | { kind: "host"; id: string | null; folder: string[]; section?: "tunnels" }
  | { kind: "folder"; folder: string[] }
  | { kind: "identity"; id: string | null };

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
  editor: null,
  editorSeq: 0,
  editorDirty: null,
  discardAsk: null,
  flyoverWidth: 480,
}));
/** The rail is hidden while the flyover is open and comes back as it was; derived, so the saved choice never changes. */
export const useRailShown = () => useUi((s) => s.railOpen && s.editor === null);

const sameTarget = (a: EditorTarget | null, b: EditorTarget | null) => JSON.stringify(a) === JSON.stringify(b);
/** Opens `next` in the flyover (null closes it); unsaved changes ask first. Re-opening the open editor does nothing. */
export const requestEditor = (next: EditorTarget | null) => {
  const { editor, editorDirty } = useUi.getState();
  if (sameTarget(editor, next)) return;
  if (editor && editorDirty !== null) useUi.setState({ discardAsk: { next } });
  else showEditor(next);
};
/** Opens or closes without asking: after a save, or once the discard prompt says Discard. */
export const showEditor = (next: EditorTarget | null) =>
  useUi.setState((s) => ({ editor: next, editorSeq: s.editorSeq + 1, editorDirty: null, discardAsk: null }));
export const setFlyoverWidth = (flyoverWidth: number) => useUi.setState({ flyoverWidth });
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
export const resetOnLock = () =>
  useUi.setState((s) => ({
    active: "hosts",
    cardsOpen: null,
    locks: s.locks + 1,
    editor: null,
    editorDirty: null,
    discardAsk: null,
  }));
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
