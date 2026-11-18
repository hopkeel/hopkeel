/** ⌘ on macOS, Ctrl elsewhere. macOS also keeps its own window buttons. Mock this module to test the mac path. */
export const IS_MAC = /Mac/i.test(navigator.platform);
