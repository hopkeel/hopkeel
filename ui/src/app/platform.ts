/** ⌘ on macOS, Ctrl elsewhere. macOS also keeps its own window buttons. Mock this module to test the mac path. */
export const IS_MAC = /Mac/i.test(navigator.platform);
/** Windows: the local terminal has no login-shell flag. */
export const IS_WINDOWS = /Win/i.test(navigator.platform);
/** The Close tab shortcut as shown in hints. */
export const CLOSE_KEY = IS_MAC ? "⌘W" : "Ctrl+W";
/** OS files dropped on the Files view upload (ruling P22): Linux only, where `dragDropEnabled` is on. Windows and macOS
 * keep it off so host drag-to-move (HTML5) works; their drop zone shows a hint instead. */
export const OS_FILE_DROP = !IS_MAC && !IS_WINDOWS;
/** Marks the Files view's drop zone where OS file drop works: `guardExternalDrops` lets an OS drag through over it. */
export const OS_DROP_ATTR = "data-os-drop";
