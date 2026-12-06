// Keyboard capture: while a remote desktop's display has focus and its tab captures the keyboard, the app's own
// shortcuts step aside and every key goes to the desktop. Esc pressed twice gives them back (the one release chord).

/** Marks the focused display whose tab captures the keyboard. */
export const CAPTURED = '[data-keys="captured"]';

/** The key was typed into a display that captures the keyboard: the app's shortcut handlers leave it alone. */
export const keysCaptured = (e: Event) => e.target instanceof Element && !!e.target.closest(CAPTURED);

/** Set once the capture hint has been shown (device-local, a UI preference only). */
export const HINT_KEY = "hopkeel.remote.captureHint";

/** A second Esc this soon after the first gives the keyboard back; the first one still reaches the desktop. */
export const DOUBLE_ESC_MS = 500;
/** The release chord, as the session shows it. */
export const RELEASE_CHORD = "Esc Esc";
