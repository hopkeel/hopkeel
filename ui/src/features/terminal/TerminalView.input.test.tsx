// Task T: the terminal's input polish through the real view, with a stand-in xterm: the paste warning on a paste
// event, copy-on-select, right-click paste, the text menu (right-click, Shift+right-click, Shift+F10) and ligatures.
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

type KeyHandler = (e: KeyboardEvent) => boolean;
const term = vi.hoisted(() => ({
  keys: [] as ((e: KeyboardEvent) => boolean)[],
  selection: "",
  pasted: [] as string[],
  cleared: 0,
  selectedAll: 0,
  addons: [] as string[],
  disposed: [] as string[],
  mouse: "none",
  focused: 0,
}));
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    unicode = { activeVersion: "" };
    options: Record<string, unknown> = {};
    buffer = { active: { type: "normal" }, onBufferChange: () => ({ dispose() {} }) };
    get modes() {
      return { mouseTrackingMode: term.mouse };
    }
    cols = 80;
    rows = 24;
    element: HTMLElement | undefined;
    textarea: HTMLTextAreaElement | undefined;
    open(el: HTMLElement) {
      const ta = document.createElement("textarea");
      el.appendChild(ta);
      this.element = el;
      this.textarea = ta;
    }
    loadAddon(a: { constructor: { name: string } }) {
      term.addons.push(a.constructor.name);
    }
    attachCustomKeyEventHandler(h: KeyHandler) {
      term.keys.push(h);
    }
    hasSelection() {
      return term.selection !== "";
    }
    getSelection() {
      return term.selection;
    }
    selectAll() {
      term.selectedAll++;
    }
    clear() {
      term.cleared++;
    }
    paste(t: string) {
      term.pasted.push(t);
    }
    refresh() {}
    focus() {
      term.focused++;
    }
    dispose() {}
    onResize() {
      return { dispose() {} };
    }
    // Task 21's prompt-mark, progress and output watch (session/useTermWatch.ts).
    parser = { registerOscHandler: () => ({ dispose() {} }) };
    onWriteParsed() {
      return { dispose() {} };
    }
    onData() {
      return { dispose() {} };
    }
    onTitleChange() {
      return { dispose() {} };
    }
  },
}));
vi.mock("@xterm/xterm/css/xterm.css", () => ({}));
vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    fit() {}
  },
}));
// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the view calls
vi.mock("@xterm/addon-search", () => ({ SearchAddon: class {} }));
// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the view calls
vi.mock("@xterm/addon-unicode11", () => ({ Unicode11Addon: class {} }));
// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the view calls
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));
vi.mock("@xterm/addon-webgl", () => ({
  WebglAddon: class {
    onContextLoss() {}
    dispose() {
      term.disposed.push("WebglAddon");
    }
  },
}));
vi.mock("@xterm/addon-ligatures", () => ({
  LigaturesAddon: class {
    dispose() {
      term.disposed.push("LigaturesAddon");
    }
  },
}));
vi.mock("./useSession", () => ({ useSession: () => {} }));
const mac = vi.hoisted(() => ({ on: false }));
vi.mock("../../app/platform", async (orig: () => Promise<Record<string, unknown>>) => ({
  ...(await orig()),
  get IS_MAC() {
    return mac.on;
  },
}));
const clip = vi.hoisted(() => ({ copyText: vi.fn(async (_t: string) => {}), readText: vi.fn(async () => "") }));
vi.mock("../../app/clipboard", () => ({ copyText: clip.copyText }));
// P123: a paste with no paste event reads through the browser's own API, inside the click; no command reads it.
vi.mock("../../bindings", () => ({ commands: {} }));
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { setSetting } from "../../state/tabs";
import { usePanes } from "../panes/panes";
import { TerminalView } from "./TerminalView";
import { usePasteAsk } from "./pasteGuard";

const settle = () => act(() => new Promise((r) => setTimeout(r, 0)));
async function view() {
  const id = useSessions.getState().open({ quick: "u@a" });
  useSessions.getState().markUp(id, `back-${id}`);
  const r = render(<TerminalView sessionId={id} />);
  await settle();
  const el = r.container.querySelector(".tv-term");
  if (!(el instanceof HTMLElement)) throw new Error("no .tv-term");
  return { id, el };
}
const key = (init: KeyboardEventInit) => {
  const e = new KeyboardEvent("keydown", { cancelable: true, ...init });
  const h = term.keys[term.keys.length - 1];
  return { passed: h?.(e), e };
};
const menuItems = () => screen.getAllByRole("menuitem").map((m) => m.textContent);

beforeEach(() => {
  Object.assign(term, {
    keys: [],
    selection: "",
    pasted: [],
    cleared: 0,
    selectedAll: 0,
    addons: [],
    disposed: [],
    mouse: "none",
    focused: 0,
  });
  clip.copyText.mockClear();
  clip.readText.mockReset();
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { readText: clip.readText } });
  useSessions.setState({ sessions: {} });
  usePanes.setState({ trees: {}, focused: {}, broadcast: {}, picking: null, route: {} });
  usePasteAsk.setState({ ask: null });
  useHosts.setState({ hosts: [] });
  setSetting({ pasteAsk: true, pasteSkip: [], copyOnSelect: false, rightClickPaste: false, ligatures: false });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it("a paste event with a line break asks first; one line pastes at once", async () => {
  const { id, el } = await view();
  const paste = (text: string) => {
    const e = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(e, "clipboardData", { value: { getData: () => text } });
    el.dispatchEvent(e);
  };
  paste("ls");
  expect(term.pasted).toEqual(["ls"]);
  paste("ls\n");
  expect(term.pasted).toEqual(["ls"]);
  expect(usePasteAsk.getState().ask).toMatchObject({ from: id, n: 1 });
});

it("copy-on-select copies a drag's selection on release, only when on, through the plain copy path", async () => {
  const { el } = await view();
  term.selection = "uptime";
  el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 }));
  window.dispatchEvent(new MouseEvent("mouseup"));
  expect(clip.copyText).not.toHaveBeenCalled();
  setSetting({ copyOnSelect: true });
  el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 }));
  window.dispatchEvent(new MouseEvent("mouseup"));
  // No clear-after: terminal text is not a secret.
  expect(clip.copyText.mock.calls).toEqual([["uptime"]]);
  // A release with no drag begun here copies nothing.
  window.dispatchEvent(new MouseEvent("mouseup"));
  expect(clip.copyText).toHaveBeenCalledTimes(1);
});

it("right-click opens the text menu; Copy is greyed with its reason until there is a selection", async () => {
  const { el } = await view();
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  expect(await screen.findByRole("menu", { name: "Terminal actions" })).toBeInTheDocument();
  expect(menuItems()).toEqual([
    "CopySelect text first.",
    "Paste",
    "Select all",
    "Clear",
    expect.stringMatching(/^Find…/),
    "Split right",
    "Split down",
    "Broadcast…The tab has one pane; split it first.",
  ]);
  expect(screen.getByRole("menuitem", { name: "Copy" })).toHaveAccessibleDescription("Select text first.");
  expect(clip.readText).not.toHaveBeenCalled();
  await userEvent.keyboard("{Escape}");
  term.selection = "a\nb";
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  expect(menuItems().slice(0, 4)).toEqual(["Copy", "Paste", "Paste selection", "Select all"]);
  await userEvent.click(screen.getByRole("menuitem", { name: "Paste selection" }));
  // Pasting the selection goes through the multi-line warning too.
  expect(usePasteAsk.getState().ask).toMatchObject({ n: 2 });
});

it("the menu's items are taken as it opens, not on each render", async () => {
  const { id, el } = await view();
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  expect(screen.getByRole("menuitem", { name: "Copy" })).toHaveAttribute("aria-disabled", "true");
  term.selection = "x";
  act(() => useSessions.getState().setOscTitle(id, "vim"));
  expect(screen.getByRole("menuitem", { name: "Copy" })).toHaveAttribute("aria-disabled", "true");
  expect(screen.queryByRole("menuitem", { name: "Paste selection" })).toBeNull();
});

it("the menu's items act on the terminal", async () => {
  const { el } = await view();
  term.selection = "x";
  for (const [label, check] of [
    ["Copy", () => expect(clip.copyText).toHaveBeenCalledWith("x")],
    ["Select all", () => expect(term.selectedAll).toBe(1)],
    ["Clear", () => expect(term.cleared).toBe(1)],
    ["Find…", () => expect(screen.getByRole("search")).toBeInTheDocument()],
  ] as const) {
    await userEvent.pointer({ keys: "[MouseRight]", target: el });
    await userEvent.click(screen.getByRole("menuitem", { name: label }));
    check();
  }
  clip.readText.mockResolvedValue("whoami");
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  await userEvent.click(screen.getByRole("menuitem", { name: "Paste" }));
  await waitFor(() => expect(term.pasted).toEqual(["whoami"]));
});

it("with Right-click pastes on, right-click pastes and Shift+right-click opens the menu", async () => {
  const { el } = await view();
  setSetting({ rightClickPaste: true });
  clip.readText.mockResolvedValue("a\nb");
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  expect(screen.queryByRole("menu")).toBeNull();
  // Through the multi-line warning.
  await waitFor(() => expect(usePasteAsk.getState().ask).toMatchObject({ n: 2 }));
  expect(term.pasted).toEqual([]);
  act(() => {
    el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, shiftKey: true }));
  });
  expect(await screen.findByRole("menu", { name: "Terminal actions" })).toBeInTheDocument();
});

it("while the program reports the mouse, right-click is the program's; Shift+right-click opens the menu", async () => {
  const { el } = await view();
  term.mouse = "vt200";
  const reads = clip.readText.mock.calls.length;
  for (const paste of [false, true]) {
    setSetting({ rightClickPaste: paste });
    const e = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2 });
    act(() => void el.dispatchEvent(e));
    // No native menu either (A-09).
    expect(e.defaultPrevented).toBe(true);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(clip.readText).toHaveBeenCalledTimes(reads);
  }
  act(() => {
    el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, shiftKey: true }));
  });
  expect(await screen.findByRole("menu", { name: "Terminal actions" })).toBeInTheDocument();
  setSetting({ rightClickPaste: false });
});

it("a terminal that is not up offers no Paste in its menu", async () => {
  const { id, el } = await view();
  act(() => useSessions.getState().fail(id, { kind: "Io", message: "gone", details: null } as never));
  term.selection = "x";
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  const items = menuItems();
  expect(items).toContain("Copy");
  expect(items).not.toContain("Paste");
  expect(items).not.toContain("Paste selection");
});

it("macOS: under mouse reporting Option+right-click opens the menu, as Option forces selection there", async () => {
  mac.on = true;
  try {
    const { el } = await view();
    term.mouse = "vt200";
    const click = (init: MouseEventInit) => {
      const e = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, ...init });
      act(() => void el.dispatchEvent(e));
    };
    click({ shiftKey: true });
    expect(screen.queryByRole("menu")).toBeNull();
    click({ altKey: true });
    expect(await screen.findByRole("menu", { name: "Terminal actions" })).toBeInTheDocument();
  } finally {
    mac.on = false;
  }
});

it("P123: a refused read names the paste key and focuses the terminal, with no other read", async () => {
  const { el } = await view();
  clip.readText.mockRejectedValue(new DOMException("denied", "NotAllowedError"));
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  await userEvent.click(screen.getByRole("menuitem", { name: "Paste" }));
  expect(await screen.findByText("Press Ctrl+Shift+V to paste")).toBeInTheDocument();
  expect(term.focused).toBeGreaterThan(0);
  expect(clip.readText).toHaveBeenCalledTimes(1);
  expect(term.pasted).toEqual([]);
});

it("P123: with Right-click pastes on, a refused read shows the same note; no clipboard API at all does too", async () => {
  const { el } = await view();
  setSetting({ rightClickPaste: true });
  try {
    clip.readText.mockRejectedValue(new DOMException("denied", "NotAllowedError"));
    await userEvent.pointer({ keys: "[MouseRight]", target: el });
    expect(await screen.findByText("Press Ctrl+Shift+V to paste")).toBeInTheDocument();
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: undefined });
    await userEvent.pointer({ keys: "[MouseRight]", target: el });
    expect(await screen.findByText("Press Ctrl+Shift+V to paste")).toBeInTheDocument();
    expect(term.pasted).toEqual([]);
  } finally {
    setSetting({ rightClickPaste: false });
  }
});

it("P123: menu Paste reads with the browser's readText, called inside the click (the user gesture)", async () => {
  const { el } = await view();
  clip.readText.mockResolvedValue("whoami");
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  const item = screen.getByRole("menuitem", { name: "Paste" });
  act(() => item.click());
  // Synchronously, before any await: the read runs in the click's own task.
  expect(clip.readText).toHaveBeenCalledTimes(1);
  await waitFor(() => expect(term.pasted).toEqual(["whoami"]));
});

it("Shift+F10 and the Menu key open the menu from the terminal and stay out of the shell; Ctrl+F still reaches it", async () => {
  await view();
  const { passed, e } = key({ key: "F10", shiftKey: true });
  expect(passed).toBe(false);
  expect(e.defaultPrevented).toBe(true);
  expect(await screen.findByRole("menu", { name: "Terminal actions" })).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  expect(key({ key: "ContextMenu" }).passed).toBe(false);
  expect(await screen.findByRole("menu", { name: "Terminal actions" })).toBeInTheDocument();
  expect(key({ key: "F10" }).passed).toBe(true);
  // Exactly Shift+F10 or the bare Menu key (A-06): with another modifier the key is the shell's.
  for (const k of [
    { key: "F10", shiftKey: true, ctrlKey: true },
    { key: "F10", shiftKey: true, altKey: true },
    { key: "F10", shiftKey: true, metaKey: true },
    { key: "ContextMenu", ctrlKey: true },
    { key: "ContextMenu", shiftKey: true },
  ])
    expect(key(k).passed).toBe(true);
  expect(key({ key: "f", ctrlKey: true }).passed).toBe(true);
});

it("ligatures load only while the setting is on, are disposed when it goes off, and WebGL reloads each time", async () => {
  await view();
  expect(term.addons).not.toContain("LigaturesAddon");
  expect(term.addons.filter((a) => a === "WebglAddon")).toHaveLength(1);
  act(() => setSetting({ ligatures: true }));
  await waitFor(() => expect(term.addons).toContain("LigaturesAddon"));
  expect(term.addons.filter((a) => a === "WebglAddon")).toHaveLength(2);
  act(() => setSetting({ ligatures: false }));
  expect(term.disposed).toEqual(["WebglAddon", "LigaturesAddon", "WebglAddon"]);
  expect(term.addons.filter((a) => a === "WebglAddon")).toHaveLength(3);
});

it("closing the menu gives focus back to the terminal, unless an item moved it (Find…, the paste dialog)", async () => {
  const { el } = await view();
  const ta = el.querySelector("textarea");
  if (!ta) throw new Error("no textarea");
  ta.focus();
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  await screen.findByRole("menu", { name: "Terminal actions" });
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(document.activeElement).toBe(ta));
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  await userEvent.click(screen.getByRole("menuitem", { name: "Select all" }));
  await waitFor(() => expect(document.activeElement).toBe(ta));
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  await userEvent.click(screen.getByRole("menuitem", { name: "Find…" }));
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "Search terminal" }));
});

it("a saved host's terminal menu offers Edit host…, which opens its editor; a quick connect's doesn't", async () => {
  const { useUi } = await import("../../state/ui");
  const { host } = await import("../../extensions/testManifest");
  useHosts.setState({
    hosts: [host({ id: "h1" })],
    // why: only id and read_only matter to the edit item
    vaults: [{ id: "v", role: "owner", read_only: false } as never],
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null });
  const { el } = await view();
  await userEvent.pointer({ keys: "[MouseRight]", target: el });
  expect(screen.queryByRole("menuitem", { name: "Edit host…" })).toBeNull();
  await userEvent.keyboard("{Escape}");
  cleanup();
  const id = useSessions.getState().open({ hostId: "h1" }, "prod-db");
  useSessions.getState().markUp(id, `back-${id}`);
  const r = render(<TerminalView sessionId={id} />);
  await settle();
  const term2 = r.container.querySelector(".tv-term") as HTMLElement; // why: the view renders it (as in view())
  await userEvent.pointer({ keys: "[MouseRight]", target: term2 });
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
  // The editor gives focus back to the terminal, not to whatever is left once the menu item is gone (review M3).
  expect(useUi.getState().editorInvoker).toBe(term2.querySelector("textarea"));
});
