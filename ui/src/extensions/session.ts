import { IS_WINDOWS } from "../app/platform";
import type { Session } from "../state/sessions";

/** Windows' local tab: there is no local runner there yet, so the cards say this instead of running. */
export const LOCAL_NOT_YET = "Not available on this computer yet";
export const notYetHere = (s: Session | undefined) => !!s?.target.local && IS_WINDOWS;

/** The backend session an extension's rows run on while the tab is up: an SSH session, or the local tab's (the
 * backend runs its rows on this computer, as fixed programs with no shell). Null otherwise. */
export const runKey = (s: Session | undefined) => (s && s.state === "up" && !notYetHere(s) ? s.backendId : null);

/** How a card names where it runs. */
export const place = (local: boolean | undefined) => (local ? "this computer" : "this host");
