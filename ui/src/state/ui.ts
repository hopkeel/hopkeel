import type { GuacField } from "../bindings";
import { create } from "zustand";
import { useHosts } from "./hosts";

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
  settingsFocus:
    "local" | "passphrase" | "security" | "extensions" | "vaults" | "devices" | "regenerate" | "tabs" | null;
  /** The extension whose page Settings › Extensions should open (a card's "Extension settings…"). */
  extensionFocus: string | null;
  /** The editor open in the side flyover (one for the whole window: it stays open across tab switches). */
  editor: EditorTarget | null;
  /** Bumped on every open, so a new target remounts the editor with fresh state. */
  editorSeq: number;
  /** The open editor's name while it has unsaved changes (for the discard prompt); null when clean. */
  editorDirty: string | null;
  /** The Snippets tab's editor's name while it has unsaved changes; null when clean (Install and restart waits). */
  snippetDirty: string | null;
  /** The discard prompt is up; `next` is what opens after Discard (null: just close). */
  discardAsk: { next: EditorTarget | null } | null;
  /** Why the open editor's entity changed under it (deleted, its folder moved, its key rotated) while it had unsaved
   * changes; it can then only close. */
  editorGone: string | null;
  /** Why a clean editor is reloading in place (the reload branch of `markEditorGone`); null when it is not. */
  editorReloading: string | null;
  /** A key or snippet asked for from elsewhere ("Edit key…", "Edit snippet…"): the Keychain or Snippets tab shows
   * and selects it, then clears this. */
  itemFocus: { kind: "key" | "snippet"; id: string } | null;
  /** The open identity editor's key as it loaded (null: none), to spot a rotation under it. */
  editorKey: string | null;
  /** The control that asked for the open editor; focus goes back to it on close. */
  editorInvoker: HTMLElement | null;
  /** Flyover width in px; per session, never persisted. */
  flyoverWidth: number;
};

/** What the flyover edits. `folder` is snapshotted at open, so browsing the list does not reload the form. */
export type EditorTarget =
  | { kind: "host"; id: string | null; folder: string[]; vaultId?: string | null; section?: "tunnels" }
  | { kind: "folder"; folder: string[]; vaultId?: string | null }
  | { kind: "vault"; mode: "clone" | "create" }
  | { kind: "remote" }
  | { kind: "identity"; id: string | null }
  | { kind: "person"; vaultId: string }
  | { kind: "invite"; vaultId: string }
  | { kind: "join" }
  | { kind: "share" }
  | { kind: "device" }
  | { kind: "replace"; vaultId: string; person: string; name: string }
  | { kind: "conflict"; vaultId: string; path: string }
  /** Settings › Remote desktop's Add server. */
  | { kind: "guac-add" }
  /** A password server's sign-in form, with the fields its first round asked for. */
  | { kind: "guac-signin"; serverId: string; fields: readonly GuacField[] };

const RAIL_KEY = "hopkeel.rail.open";
const OLD_KEY = "hopkeel.details.open";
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
  snippetDirty: null,
  discardAsk: null,
  editorGone: null,
  editorReloading: null,
  itemFocus: null,
  editorKey: null,
  editorInvoker: null,
  flyoverWidth: 480,
}));
/** The rail is hidden while the flyover is open and comes back as it was; derived, so the saved choice never changes. */
export const useRailShown = () => useUi((s) => s.railOpen && s.editor === null);

const sameTarget = (a: EditorTarget | null, b: EditorTarget | null) => JSON.stringify(a) === JSON.stringify(b);
/** The focused control, unless it is inside the flyover (its own Cancel or ×): that one is about to go. */
const invoker = () => {
  const a = document.activeElement;
  return a instanceof HTMLElement && a !== document.body && !a.closest(".flyover") ? a : null;
};
/** Opens `next` in the flyover (null closes it); unsaved changes ask first. Re-opening the open editor does nothing.
 * `back` is where focus returns when it closes, when the focused control won't be there by then (a menu item: the
 * terminal or the tab whose menu it was, review M3); otherwise the focused control. */
export const requestEditor = (next: EditorTarget | null, back?: HTMLElement | null) => {
  const { editor, editorDirty, editorGone } = useUi.getState();
  if (sameTarget(editor, next)) return;
  // Taken now, not when the editor mounts: by then a palette or the previous editor has moved focus.
  if (next && !document.activeElement?.closest(".flyover")) useUi.setState({ editorInvoker: back ?? invoker() });
  // Gone: the changes can't be saved, so there is nothing to keep.
  if (editor && editorDirty !== null && editorGone === null) useUi.setState({ discardAsk: { next } });
  else showEditor(next);
};
/** Opens or closes without asking: after a save, or once the discard prompt says Discard. */
export const showEditor = (next: EditorTarget | null) =>
  useUi.setState((s) => ({
    editor: next,
    editorSeq: s.editorSeq + 1,
    editorDirty: null,
    discardAsk: null,
    editorGone: null,
    editorReloading: null,
  }));
/**
 * The one rule for an editor whose entity changed under it (deleted, its folder moved, its identity's key rotated):
 * Save would write the old state back. A dirty editor says why and can only close; a clean one closes, or with
 * `reload` loads the entity again in place (a new target object, which the editor's load effect follows; no remount,
 * so focus stays where it is).
 */
export const markEditorGone = (why: string, reload?: EditorTarget) => {
  if (useUi.getState().editorDirty !== null) useUi.setState({ editorGone: why, discardAsk: null });
  else if (reload) useUi.setState({ editor: { ...reload }, editorReloading: why });
  else showEditor(null);
};
/**
 * An editor's load landed. False when it must be ignored: the editor reloads in place and became dirty while the
 * fetch was in flight (P84), so it is gone instead, with the reason the reload was for.
 */
export const reloadLanded = () => {
  const { editorReloading, editorDirty } = useUi.getState();
  if (editorReloading !== null && editorDirty !== null) {
    useUi.setState({ editorGone: editorReloading, editorReloading: null, discardAsk: null });
    return false;
  }
  if (editorReloading !== null) useUi.setState({ editorReloading: null });
  return true;
};
/** An editor's load failed: whatever reload it was for is over (the editor shows the error). */
export const reloadFailed = () => useUi.setState({ editorReloading: null });
/** Host `id` moved to folder `to` (dragged or pasted): an editor open on it would save the old folder back (P83). */
export const editorHostMoved = (id: string, to: readonly string[]) => {
  const t = useUi.getState().editor;
  if (t?.kind !== "host" || t.id !== id) return;
  const where = to.join("/") || (useHosts.getState().vault?.name ?? "the top level");
  // A new `folder` array reloads the clean editor, which reads the host's folder again.
  markEditorGone(`This host was moved to ${where}`, { ...t, folder: [...t.folder] });
};
const under = (p: readonly string[], base: readonly string[]) => base.every((x, i) => p[i] === x);
/**
 * Folder `from` moved (or was renamed) to `to`. Call it after the move commits and before the host list refreshes:
 * a saved host's folder is read from the list. A folder editor on or inside it is gone (P73); a host editor whose host
 * was loaded inside it reloads (a new host follows the move), or, with unsaved changes, is gone.
 */
export const editorFolderMoved = (from: readonly string[], to: readonly string[]) => {
  const t = useUi.getState().editor;
  if (t?.kind === "folder" && under(t.folder, from)) markEditorGone("This folder was moved");
  if (t?.kind !== "host") return;
  const loaded = t.id ? useHosts.getState().hosts.find((h) => h.id === t.id)?.folder : t.folder;
  if (!loaded || !under(loaded, from)) return;
  // A new array either way: the host editor loads again when its `folder` changes.
  const folder = t.id ? [...t.folder] : [...to, ...t.folder.slice(from.length)];
  markEditorGone("This host's folder was moved", { ...t, folder });
};
/** Folder `path` was deleted: a folder editor on or inside it, or a new host's editor there, is gone. A saved host's
 * editor follows its host's own delete. */
export const editorFolderDeleted = (path: readonly string[]) => {
  const t = useUi.getState().editor;
  if (t?.kind === "folder" && under(t.folder, path)) markEditorGone("This folder was deleted");
  else if (t?.kind === "host" && !t.id && under(t.folder, path)) markEditorGone("This host's folder was deleted");
};
export const setFlyoverWidth = (flyoverWidth: number) => useUi.setState({ flyoverWidth });
export const toggleRail = () => {
  // The flyover hides the rail; a toggle now would flip the saved choice unseen.
  if (useUi.getState().editor) return;
  const railOpen = !useUi.getState().railOpen;
  useUi.setState({ railOpen });
  try {
    localStorage.setItem(RAIL_KEY, railOpen ? "1" : "0");
  } catch {
    /* not persisted */
  }
};
/** Shows key or snippet `id` in its own tab, selected (keys and snippets are edited there, not in the flyover). */
export const showItem = (kind: "key" | "snippet", id: string) => {
  useUi.setState({ itemFocus: { kind, id } });
  useUi.getState().openTool(kind === "key" ? "tool:keychain" : "tool:snippets");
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
    editorGone: null,
    editorReloading: null,
    editorKey: null,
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
