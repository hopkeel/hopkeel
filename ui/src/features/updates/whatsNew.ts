import { create } from "zustand";
import type { AppStatus } from "../../bindings";
// CHANGELOG.md's text, built into the app (vite.config.ts, changelogText).
import CHANGELOG from "../../../../CHANGELOG.md";
import { isVersion, parseChangelog, since, upTo, type Release } from "./changelog";

/** This device's record of the version it last ran (device-local, like the other page settings). */
export const LAST_KEY = "hopkeel.lastVersion";

/**
 * The open What's new: on the first launch after an update (`since` is the version last run, or null when the version
 * before kept no record), or reopened from Settings › About.
 */
export type WhatsNewView =
  | { readonly mode: "launch"; readonly since: string | null; readonly releases: readonly Release[] }
  | { readonly mode: "about"; readonly releases: readonly Release[] };

export const useWhatsNew = create<{ view: WhatsNewView | null }>(() => ({ view: null }));

/**
 * What the first launch shows. `stored` is the recorded last version (null: none). With no record, a fresh install
 * (nothing here before: `fresh`) shows nothing; an install from before the record was kept shows this version.
 */
export function launchView(md: string, stored: string | null, current: string, fresh: boolean): WhatsNewView | null {
  const all = parseChangelog(md);
  const releases =
    stored !== null ? since(all, stored, current) : fresh ? [] : all.filter((r) => r.version === current);
  return releases.length ? { mode: "launch", since: stored, releases } : null;
}

let firstStatus: AppStatus | null = null;
/** The app's first status this run. "Setup" means nothing was here: a fresh install, a reset, a new paired device. */
export function noteFirstStatus(s: AppStatus) {
  firstStatus ??= s;
  // Recorded now, not at the first unlock: quitting before it (on the recovery key screen) is still a fresh install.
  if (s === "Setup")
    try {
      localStorage.setItem(LAST_KEY, APP_VERSION);
    } catch {
      // No storage: nothing is ever shown.
    }
}

let decided = false;
/** Once per run, at the first unlock: shows what changed since the version last run, then records this one. */
export function showOnLaunch() {
  if (decided) return;
  decided = true;
  let stored: string | null = null;
  try {
    const v = localStorage.getItem(LAST_KEY);
    stored = v !== null && isVersion(v) ? v : null;
    localStorage.setItem(LAST_KEY, APP_VERSION);
  } catch {
    // No storage: nothing is shown, as on a fresh install.
    return;
  }
  // Unknown counts as fresh: without the app's status there's no telling an old install from a new one.
  const view = launchView(CHANGELOG, stored, APP_VERSION, firstStatus === null || firstStatus === "Setup");
  if (view) useWhatsNew.setState({ view });
}

export function openWhatsNew() {
  useWhatsNew.setState({ view: { mode: "about", releases: upTo(parseChangelog(CHANGELOG), APP_VERSION) } });
}

export const closeWhatsNew = () => useWhatsNew.setState({ view: null });
