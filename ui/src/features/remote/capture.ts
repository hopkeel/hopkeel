// Keyboard capture: while a remote desktop's display has focus and its tab captures the keyboard, the app's own
// shortcuts step aside and every key goes to the desktop (hold Escape to get them back).

/** Marks the focused display whose tab captures the keyboard. */
export const CAPTURED = '[data-keys="captured"]';

/** The key was typed into a display that captures the keyboard: the app's shortcut handlers leave it alone. */
export const keysCaptured = (e: Event) => e.target instanceof Element && !!e.target.closest(CAPTURED);

/** Set once the capture hint has been shown (device-local, a UI preference only). */
export const HINT_KEY = "hopkeel.remote.captureHint";
