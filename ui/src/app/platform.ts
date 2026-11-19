/** ⌘ on macOS, Ctrl elsewhere. macOS also keeps its own window buttons. Mock this module to test the mac path. */
export const IS_MAC = /Mac/i.test(navigator.platform);
/** Windows: the local terminal has no login-shell flag. */
export const IS_WINDOWS = /Win/i.test(navigator.platform);
/** The Close tab shortcut as shown in hints. */
export const CLOSE_KEY = IS_MAC ? "⌘W" : "Ctrl+W";
