// Every Hopkeel copy goes through `copyText`, so a timed clear can tell whether Hopkeel copied
// something else since. What it cannot know: a copy made outside Hopkeel (another app, or the
// terminal's own selection copy) within the delay is cleared too, and nothing is cleared if
// Hopkeel quits first. The webview cannot read the clipboard without a permission prompt, so it
// does not check what is there before clearing. The clear runs from a timer, outside a user
// gesture: a webview that refuses clipboard writes without one (WebKit on macOS and Linux may)
// leaves the code there, and the failure is swallowed. Not yet checked in a packaged build.
let copies = 0;

/** Copies `text`; with `clearAfterMs`, empties the clipboard after that long unless Hopkeel copied again. */
export async function copyText(text: string, clearAfterMs?: number): Promise<void> {
  if (!navigator.clipboard) throw new Error("clipboard unavailable");
  const mine = ++copies;
  await navigator.clipboard.writeText(text);
  if (clearAfterMs === undefined) return;
  setTimeout(() => {
    if (copies === mine) navigator.clipboard.writeText("").catch(() => {});
  }, clearAfterMs);
}
