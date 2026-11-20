// P123: no Tauri command returns clipboard contents; the webview reads it only through the browser, in a gesture.
import { expect, it } from "vitest";
// oxlint-disable-next-line import/default -- Vite's ?raw import gives the file's source text as its default export
import text from "../bindings.ts?raw";
import { commands } from "../bindings";

it("has no read_clipboard_text command", () => {
  expect(text).not.toContain("read_clipboard_text");
  expect(text).toContain('"copy_env_value"');
  expect(Object.keys(commands)).not.toContain("readClipboardText");
});
