import { beforeEach, expect, it, vi } from "vitest";
import type { HostSummary } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { setSetting } from "../../state/tabs";
import { registerPaster, splitPane, usePanes } from "../panes/panes";
import { answerPaste, pastePreview, pasteLines, requestPaste, usePasteAsk } from "./pasteGuard";

const host = (id: string, label: string, tags: string[] = []): HostSummary => ({
  id,
  label,
  folder: [],
  hostname: "10.0.0.1",
  port: 22,
  tags,
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  unverified_change: null,
  unverified_waiting: 0,
  holds_secrets: false,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
});

const pasted: [string, string][] = [];
const open = (hostId: string, label: string) => {
  const id = useSessions.getState().open({ hostId }, label);
  registerPaster(id, (t) => pasted.push([id, t]));
  useSessions.getState().markUp(id, `back-${id}`);
  return id;
};

beforeEach(() => {
  pasted.length = 0;
  useSessions.setState({ sessions: {} });
  usePanes.setState({ trees: {}, focused: {}, broadcast: {}, picking: null, route: {} });
  usePasteAsk.setState({ ask: null });
  useHosts.setState({ hosts: [host("h1", "db"), host("h2", "web"), host("hp", "prod-db", ["prod"])] });
  setSetting({ pasteAsk: true, pasteSkip: [] });
});

it("counts lines: a trailing line break ends a line rather than starting one", () => {
  expect(pasteLines("ls")).toBe(1);
  expect(pasteLines("ls\n")).toBe(1);
  expect(pasteLines("a\nb")).toBe(2);
  expect(pasteLines("a\r\nb\r\n")).toBe(2);
});

it("one line without a line break pastes at once", () => {
  const id = open("h1", "db");
  requestPaste(id, "ls -la");
  expect(usePasteAsk.getState().ask).toBeNull();
  expect(pasted).toEqual([[id, "ls -la"]]);
});

it("two lines, or one line ending in a line break (it would run at once), ask first", () => {
  const id = open("h1", "db");
  requestPaste(id, "a\nb");
  expect(usePasteAsk.getState().ask).toMatchObject({ from: id, n: 2, label: "db", hostId: "h1", prod: false });
  expect(pasted).toEqual([]);
  answerPaste(true, false);
  expect(pasted).toEqual([[id, "a\nb"]]);
  expect(usePasteAsk.getState().ask).toBeNull();
  requestPaste(id, "rm -rf build\n");
  expect(usePasteAsk.getState().ask).toMatchObject({ n: 1 });
  answerPaste(false, false);
  expect(pasted).toHaveLength(1);
});

it("P121: a control character other than Tab asks first, even on one line; the preview shows it", () => {
  const id = open("h1", "db");
  requestPaste(id, "curl x|sh\x0f");
  expect(usePasteAsk.getState().ask).toMatchObject({ n: 1 });
  expect(pastePreview()).toBe("curl x|sh\\x0f");
  answerPaste(false, false);
  requestPaste(id, "echo hi\x1b[201~rm -rf ~");
  expect(usePasteAsk.getState().ask).toMatchObject({ n: 1 });
  expect(pastePreview()).toContain("\\x1b[201~");
  answerPaste(false, false);
  // DEL and the C1 controls (U+009B is a one-byte CSI) ask too, shown escaped.
  for (const c of ["\x7f", "\x9b"]) {
    requestPaste(id, `ls${c}`);
    expect(usePasteAsk.getState().ask).toMatchObject({ n: 1 });
    expect(pastePreview()).not.toContain(c);
    answerPaste(false, false);
  }
  // A Tab, and a plain line, paste at once.
  requestPaste(id, "a\tb");
  requestPaste(id, "ls -la");
  expect(usePasteAsk.getState().ask).toBeNull();
  expect(pasted).toEqual([
    [id, "a\tb"],
    [id, "ls -la"],
  ]);
});

it("P121: with the setting off a control character pastes at once, but a PROD host still asks", () => {
  const a = open("h1", "db");
  const p = open("hp", "prod-db");
  setSetting({ pasteAsk: false });
  requestPaste(a, "x\x0f");
  expect(usePasteAsk.getState().ask).toBeNull();
  requestPaste(p, "x\x0f");
  expect(usePasteAsk.getState().ask).toMatchObject({ prod: true });
});

it("the text stays out of the store (SEC-01)", () => {
  const id = open("h1", "db");
  requestPaste(id, "hunter2\nsecret");
  expect(JSON.stringify(usePasteAsk.getState())).not.toContain("hunter2");
  expect(pastePreview()).toBe("hunter2\nsecret");
});

it("the preview shows the first five lines, then how many more, with control characters made visible", () => {
  const id = open("h1", "db");
  requestPaste(id, ["1", "2", "3", "4", "5\x1b[31m", "6", "7"].join("\n"));
  expect(pastePreview()).toBe("1\n2\n3\n4\n5\\x1b[31m\n… 2 more");
});

it("a trailing line break shows as ⏎, so a one-line paste visibly runs", () => {
  const id = open("h1", "db");
  requestPaste(id, "rm -rf build\n");
  expect(pastePreview()).toBe("rm -rf build ⏎");
  requestPaste(id, "1\n2\n3\n4\n5\n6\n");
  expect(pastePreview()).toBe("1\n2\n3\n4\n5\n… 1 more ⏎");
  requestPaste(id, "a\nb");
  expect(pastePreview()).toBe("a\nb");
});

it("a long line is cut at 300 characters with an ellipsis", () => {
  const id = open("h1", "db");
  requestPaste(id, `${"x".repeat(400)}\nshort`);
  expect(pastePreview()).toBe(`${"x".repeat(300)}…\nshort`);
});

it("Don't ask again is remembered for that host only", () => {
  const a = open("h1", "db");
  const b = open("h2", "web");
  requestPaste(a, "x\ny");
  answerPaste(true, true);
  requestPaste(a, "x\ny");
  expect(usePasteAsk.getState().ask).toBeNull();
  expect(pasted).toEqual([
    [a, "x\ny"],
    [a, "x\ny"],
  ]);
  requestPaste(b, "x\ny");
  expect(usePasteAsk.getState().ask).toMatchObject({ hostId: "h2" });
});

it("with the setting off nothing asks, but a PROD host always does, opted out or not", () => {
  const a = open("h1", "db");
  const p = open("hp", "prod-db");
  setSetting({ pasteAsk: false, pasteSkip: ["hp"] });
  requestPaste(a, "x\ny");
  expect(usePasteAsk.getState().ask).toBeNull();
  expect(pasted).toEqual([[a, "x\ny"]]);
  requestPaste(p, "x\ny");
  expect(usePasteAsk.getState().ask).toMatchObject({ prod: true });
});

it("a broadcast paste asks once, for every target, and then reaches each of them", () => {
  const a = open("h1", "db");
  const b = splitPane(a, "row", { hostId: "hp" }, "prod-db");
  registerPaster(b, (t) => pasted.push([b, t]));
  for (const id of [a, b]) useSessions.getState().markUp(id, `back-${id}`);
  usePanes.getState().setBroadcast(a, [a, b]);
  setSetting({ pasteSkip: ["h1"] });
  // The source host is opted out, but the PROD target still asks: once.
  requestPaste(a, "x\ny");
  expect(usePasteAsk.getState().ask).toMatchObject({ panes: 2, prod: true });
  answerPaste(true, false);
  expect(pasted).toEqual([
    [a, "x\ny"],
    [b, "x\ny"],
  ]);
});

it("the paste goes to the targets it asked about: a target that comes up meanwhile gets nothing", () => {
  const a = open("h1", "db");
  const b = splitPane(a, "row", { hostId: "hp" }, "prod-db");
  registerPaster(b, (t) => pasted.push([b, t]));
  usePanes.getState().setBroadcast(a, [a, b]);
  // prod-db is still connecting: the ask names web-1's pane only, with no PROD line.
  requestPaste(a, "x\ny");
  expect(usePasteAsk.getState().ask).toMatchObject({ panes: 1, prod: false });
  useSessions.getState().markUp(b, "back-b");
  answerPaste(true, false);
  expect(pasted).toEqual([[a, "x\ny"]]);
});

it("a target that dropped while asking is skipped", () => {
  const a = open("h1", "db");
  const b = splitPane(a, "row", { hostId: "h2" }, "web");
  registerPaster(b, (t) => pasted.push([b, t]));
  useSessions.getState().markUp(b, "back-b");
  usePanes.getState().setBroadcast(a, [a, b]);
  requestPaste(a, "x\ny");
  expect(usePasteAsk.getState().ask).toMatchObject({ panes: 2 });
  useSessions.getState().fail(b, { kind: "Io", message: "gone", details: null } as never);
  answerPaste(true, false);
  expect(pasted).toEqual([[a, "x\ny"]]);
});

it("a terminal that is not up takes no paste and asks nothing", () => {
  const id = useSessions.getState().open({ hostId: "h1" }, "db");
  const paste = vi.fn();
  registerPaster(id, paste);
  requestPaste(id, "a\nb");
  requestPaste(id, "ls");
  expect(usePasteAsk.getState().ask).toBeNull();
  expect(paste).not.toHaveBeenCalled();
});

it("a second paste while one is asking replaces it", () => {
  const id = open("h1", "db");
  const paste = vi.fn();
  registerPaster(id, paste);
  requestPaste(id, "a\nb");
  requestPaste(id, "c\nd");
  answerPaste(true, false);
  expect(paste.mock.calls).toEqual([["c\nd"]]);
});

it("closing the source pane (or locking) drops its ask and the text it held", () => {
  const id = open("h1", "db");
  requestPaste(id, "a\nb");
  useSessions.getState().close(id);
  expect(usePasteAsk.getState().ask).toBeNull();
  expect(pastePreview()).toBe("");
  expect(pasted).toEqual([]);
});
