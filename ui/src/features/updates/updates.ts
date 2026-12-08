import { Channel } from "@tauri-apps/api/core";
import { create } from "zustand";
import { commands, type InstallEvent, type UpdateCheck } from "../../bindings";
import { toAppError } from "../../app/guards";
import { remoteText } from "../../app/remoteText";
import { useUi } from "../../state/ui";
import { useEdits, type EditRow } from "../files/useEdits";

// What the restart would lose: a host, identity, folder or snippet editor with changes, or a file open in a local app
// (the edits closing a tab asks about). Named for "Save or close <name> first."; null when there is nothing.
const dirtyEditor = (s: { editorDirty: string | null; snippetDirty: string | null }) => s.editorDirty ?? s.snippetDirty;
const firstEdit = (s: { rows: Record<string, EditRow> }) => Object.values(s.rows)[0]?.name ?? null;
const named = (dirty: string | null, edit: string | null) => dirty ?? (edit === null ? null : remoteText(edit));
export const useUnsaved = () => named(useUi(dirtyEditor), useEdits(firstEdit));
export const unsavedText = (name: string) => `Save or close ${name} first.`;

/** How often a running Hopkeel asks again. */
export const DAY_MS = 24 * 60 * 60 * 1000;
/** The version whose card Later hid, on this device. */
export const LATER_KEY = "hopkeel.updateLater";

export type InstallStep =
  | { readonly step: "downloading"; readonly percent: number | null }
  | { readonly step: "verified" }
  | { readonly step: "restarting" };

type UpdateState = {
  /** The last answer; null until one comes. A failed check keeps the one before. */
  readonly found: UpdateCheck | null;
  /** When the last check answered, ms. */
  readonly checkedAt: number | null;
  readonly checking: boolean;
  /** Only Check now says a failed check; the launch and daily checks stay quiet. */
  readonly checkError: string | null;
  readonly installing: InstallStep | null;
  /** Why the install stopped (a signature that doesn't match says so). */
  readonly installError: string | null;
  /** The version whose card Later hid. */
  readonly later: string | null;
};

/** A version string of a sane length; only ever compared with the feed's version, never parsed or shown. */
const isVersion = (x: unknown): x is string => typeof x === "string" && x.length > 0 && x.length <= 64;

/** The version Later hid, as stored (TS-10): anything else in the key counts as nothing hidden. */
export function readLater(): string | null {
  try {
    const v = localStorage.getItem(LATER_KEY);
    return isVersion(v) ? v : null;
  } catch {
    return null;
  }
}

export const useUpdates = create<UpdateState>(() => ({
  found: null,
  checkedAt: null,
  checking: false,
  checkError: null,
  installing: null,
  installError: null,
  later: readLater(),
}));

/** Asks the release feed. `byHand` (Check now) says when it fails; otherwise a failure waits for the next check. */
export async function checkNow(byHand = false) {
  if (useUpdates.getState().checking || useUpdates.getState().installing) return;
  useUpdates.setState({ checking: true, ...(byHand ? { checkError: null } : {}) });
  try {
    const found = await commands.checkUpdate();
    useUpdates.setState({ found, checkedAt: Date.now(), checking: false });
  } catch (e) {
    useUpdates.setState({ checking: false, ...(byHand ? { checkError: toAppError(e).message } : {}) });
  }
}

/** Checks at launch and once a day while Hopkeel runs. */
export function watchUpdates() {
  void checkNow();
  const timer = setInterval(() => void checkNow(), DAY_MS);
  return () => clearInterval(timer);
}

/** Later: hides this version's card on this device; Settings › About still offers it. */
export function later(version: string) {
  try {
    localStorage.setItem(LATER_KEY, version);
  } catch {
    // Hidden for this run only.
  }
  useUpdates.setState({ later: version });
}

/** Install and restart, only ever from the person's click. */
export async function install() {
  const s = useUpdates.getState();
  if (s.installing || s.found?.kind !== "Ready") return;
  // Every Install and restart waits for unsaved work, whichever button asked (each shows why it is disabled).
  if (named(dirtyEditor(useUi.getState()), firstEdit(useEdits.getState())) !== null) return;
  useUpdates.setState({ installing: { step: "downloading", percent: null }, installError: null });
  const onEvent = new Channel<InstallEvent>();
  onEvent.onmessage = (e) =>
    useUpdates.setState({
      installing:
        e.kind === "Downloading"
          ? { step: "downloading", percent: e.percent }
          : e.kind === "Verified"
            ? { step: "verified" }
            : { step: "restarting" },
    });
  try {
    await commands.installUpdate(onEvent);
  } catch (e) {
    useUpdates.setState({ installing: null, installError: toAppError(e).message });
  }
}
