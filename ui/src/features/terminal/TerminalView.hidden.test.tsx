import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const fit = vi.fn();
const refresh = vi.fn();
let lose: () => void = () => {};
let roCb: () => void = () => {};
let opts: Record<string, unknown> = {};
const constructed: Record<string, unknown>[] = [];
const sessionSaw: { fontSize: unknown; fits: number }[] = [];
let setTitle: (t: string) => void = () => {};
const titleDisposed = vi.fn();
type KeyHandler = (e: KeyboardEvent) => boolean;
const keyHandlers: KeyHandler[] = [];
const buffer = { active: { type: "normal" }, onBufferChange: () => ({ dispose() {} }) };
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    unicode = { activeVersion: "" };
    options: Record<string, unknown> = {};
    constructor(o: Record<string, unknown>) {
      this.options = { ...o };
      opts = this.options;
      constructed.push({ ...o });
    }
    cols = 80;
    rows = 24;
    refresh = refresh;
    loadAddon() {}
    open() {}
    buffer = buffer;
    attachCustomKeyEventHandler(h: KeyHandler) {
      keyHandlers.push(h);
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
    onTitleChange(cb: (t: string) => void) {
      setTitle = cb;
      return { dispose: titleDisposed };
    }
  },
}));
vi.mock("@xterm/xterm/css/xterm.css", () => ({}));
vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    fit = fit;
  },
}));
// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the view calls
vi.mock("@xterm/addon-search", () => ({ SearchAddon: class {} }));
// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the view calls
vi.mock("@xterm/addon-unicode11", () => ({ Unicode11Addon: class {} }));
let openLink: () => void = () => {};
vi.mock("@xterm/addon-web-links", () => ({
  // oxlint-disable-next-line typescript/no-extraneous-class -- stand-in that captures the link handler the view passes
  WebLinksAddon: class {
    constructor(onLink: () => void) {
      openLink = onLink;
    }
  },
}));
vi.mock("@xterm/addon-webgl", () => ({
  WebglAddon: class {
    onContextLoss(cb: () => void) {
      lose = cb;
    }
    dispose() {}
  },
}));
vi.mock("./useSession", () => ({
  useSession: (_id: string, t: { options: { fontSize?: unknown } } | null) => {
    if (t && !sessionSaw.length) sessionSaw.push({ fontSize: t.options.fontSize, fits: fit.mock.calls.length });
  },
}));
import type { HostSummary } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { setSetting, useSettings } from "../../state/tabs";
import { toggleRail } from "../../state/ui";
import { addView, setMax, togglePane, useSidePane } from "../sidepane/useSidePane";
import { registerSideView, unregisterSideView } from "../sidepane/views";
import { setTheme } from "../../theme/theme";
import { EMPTY_TERM } from "../hosts/common";
import { PaneTree } from "../panes/PaneTree";
import { isUserInput, markComposed, markUserInput, splitPane, usePanes } from "../panes/panes";
import { TerminalView } from "./TerminalView";
import { THEMES } from "./themes";

const termHost = (c: HTMLElement) => {
  const el = c.querySelector(".tv-term");
  if (!(el instanceof HTMLElement)) throw new Error("no .tv-term");
  return el;
};

const HOST: HostSummary = {
  id: "h1",
  label: "db",
  folder: [],
  hostname: "10.0.0.1",
  port: 22,
  tags: [],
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
};

afterEach(() => {
  unregisterSideView("t.v");
  useSidePane.setState({ tabs: {} });
  cleanup();
});
beforeEach(() => {
  constructed.length = 0;
  keyHandlers.length = 0;
  buffer.active.type = "normal";
  sessionSaw.length = 0;
  useHosts.setState({ hosts: [] });
  fit.mockReset();
  refresh.mockReset();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(cb: () => void) {
        roCb = cb;
      }
      observe() {}
      disconnect() {}
    },
  );
});

it("does not fit (so never resizes the PTY) while the host has zero size, and fits when shown", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  const { container } = render(<TerminalView sessionId={id} />);
  await vi.waitFor(() => expect(roCb).not.toBeNull());
  await act(async () => {}); // xterm is created once the font-load promise settles
  roCb();
  expect(fit).not.toHaveBeenCalled();
  const host = termHost(container);
  Object.defineProperty(host, "clientWidth", { value: 800 });
  Object.defineProperty(host, "clientHeight", { value: 600 });
  roCb();
  expect(fit).toHaveBeenCalledTimes(1);
});

it("refits when the rail toggles", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  const { container } = render(<TerminalView sessionId={id} />);
  await vi.waitFor(() => expect(roCb).not.toBeNull());
  await act(async () => {}); // xterm is created once the font-load promise settles
  const host = termHost(container);
  Object.defineProperty(host, "clientWidth", { value: 800 });
  Object.defineProperty(host, "clientHeight", { value: 600 });
  fit.mockClear();
  act(() => toggleRail());
  expect(fit).toHaveBeenCalledTimes(1);
});

it("does not fit on rail toggle while the host is hidden (0x0)", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  render(<TerminalView sessionId={id} />);
  await act(async () => {}); // xterm is created once the font-load promise settles
  fit.mockClear();
  act(() => toggleRail());
  expect(fit).not.toHaveBeenCalled();
});

it("hides the canvas (kept mounted) while a side view is maximized", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  act(() => useSessions.getState().markUp(id, "b1"));
  // Like Files: available only while the tab has an SSH route.
  registerSideView({ id: "t.v", title: "V", order: 1, available: (c) => c.route !== null, render: () => null });
  const ctx = { tabId: id, hostId: null, backendId: "b1", route: { Session: "b1" } };
  // The tab (PaneTree) owns the side pane now: it hides its panes, each pane's canvas inside them.
  const { container } = render(<PaneTree tabId={id} />);
  const canvas = container.querySelector(".panes");
  act(() => {
    togglePane(ctx);
    addView(ctx, "t.v");
  });
  expect(canvas?.hasAttribute("hidden")).toBe(false);
  act(() => setMax(id, "t.v"));
  expect(canvas?.hasAttribute("hidden")).toBe(true);
  expect(container.querySelector(".tv-term")).not.toBeNull();
  // The maximized view stops being available (the session dropped): the canvas comes back.
  act(() => useSessions.getState().applyEvent(id, { type: "Closed", data: { reason: "lost", hop: null } }));
  expect(canvas?.hasAttribute("hidden")).toBe(false);
});

const show = (host: HTMLElement, w: number, h: number) => {
  Object.defineProperty(host, "clientWidth", { value: w, configurable: true });
  Object.defineProperty(host, "clientHeight", { value: h, configurable: true });
};

it("repaints every row when a hidden tab is shown again", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  const { container } = render(<TerminalView sessionId={id} />);
  await act(async () => {}); // xterm is created once the font-load promise settles
  const host = termHost(container);
  roCb();
  expect(refresh).not.toHaveBeenCalled();
  show(host, 800, 600);
  roCb();
  expect(refresh).toHaveBeenCalledTimes(1);
  expect(refresh).toHaveBeenCalledWith(0, 23);
  // Hidden again, then shown at the same size: still a full repaint.
  show(host, 0, 0);
  roCb();
  show(host, 800, 600);
  roCb();
  expect(refresh).toHaveBeenCalledTimes(2);
});

it("does not force a full repaint on a resize while visible", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  const { container } = render(<TerminalView sessionId={id} />);
  await act(async () => {}); // xterm is created once the font-load promise settles
  const host = termHost(container);
  show(host, 800, 600);
  roCb();
  refresh.mockClear();
  fit.mockClear();
  show(host, 900, 600);
  roCb();
  expect(fit).toHaveBeenCalledTimes(1);
  expect(refresh).not.toHaveBeenCalled();
});

it("repaints on the DOM renderer when the WebGL context is lost", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  render(<TerminalView sessionId={id} />);
  await act(async () => {}); // xterm is created once the font-load promise settles
  refresh.mockClear();
  lose();
  expect(refresh).toHaveBeenCalledWith(0, 23);
});

it("has no via bar or status footer", () => {
  const s = useSessions.getState();
  const id = s.open({ quick: "db" });
  s.applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "bastion", state: { type: "Up" } } });
  s.applyEvent(id, { type: "Progress", data: { hop_index: 1, label: "db", state: { type: "Up" } } });
  s.markUp(id, "b");
  const { container } = render(<TerminalView sessionId={id} />);
  expect(screen.queryByLabelText("Connection chain")).toBeNull();
  expect(container.querySelector(".tv footer")).toBeNull(); // the rail keeps its own footer
});

it("session warnings: announced, dismissible, shown again for a new one, and never in the way of clicks", async () => {
  const s = useSessions.getState();
  const id = s.open({ quick: "db" });
  s.markUp(id, "b");
  render(<TerminalView sessionId={id} />);
  const live = screen.getAllByRole("status").find((el) => el.classList.contains("tv-warn-live"));
  if (!live) throw new Error("no warnings live region");
  expect(live).toBeEmptyDOMElement(); // mounted empty, so the warning is announced when inserted
  // The corner lets pointer events through to the terminal (pointer-events: none in terminal.css).
  expect(live.parentElement).toHaveClass("tv-corner");
  act(() => s.applyEvent(id, { type: "Warning", data: "the accepted host key was not saved: disk full" }));
  expect(live).toHaveTextContent("1 warning(s): the accepted host key was not saved: disk full");
  await userEvent.click(screen.getByRole("button", { name: "Dismiss warnings" }));
  expect(live).toBeEmptyDOMElement();
  act(() => s.applyEvent(id, { type: "Warning", data: "second" }));
  expect(live).toHaveTextContent("1 warning(s): second");
});

it("builds xterm from the host's resolved settings, loaded before the first fit, so connect gets the right size", async () => {
  const load = vi.fn(async () => []);
  Object.defineProperty(document, "fonts", { value: { load }, configurable: true });
  try {
    const terminal = { font_family: "Fira Code", font_size: 40, theme: "nope", encoding: null, term: null };
    useHosts.setState({ hosts: [{ ...HOST, terminal }] });
    const id = useSessions.getState().open({ hostId: HOST.id });
    const { container } = render(<TerminalView sessionId={id} />);
    show(termHost(container), 800, 600);
    expect(constructed).toHaveLength(0); // xterm waits for the font
    await act(async () => {});
    expect(load).toHaveBeenCalledWith("32px Fira Code, JetBrains Mono, monospace");
    expect(constructed).toEqual([
      expect.objectContaining({ fontFamily: "Fira Code, JetBrains Mono, monospace", fontSize: 32 }),
    ]);
    expect(constructed[0]?.theme).toBe(THEMES.dark.xterm); // unknown host theme: the default (follow, app dark)
    // useSession (which sends cols/rows with connect) first sees the terminal after the fit at that font.
    expect(sessionSaw).toEqual([{ fontSize: 32, fits: 1 }]);
    expect(opts.fontSize).toBe(32); // and the font never changes afterwards
  } finally {
    Object.defineProperty(document, "fonts", { value: undefined, configurable: true });
  }
});

it("a quick connect (no host) uses the default font and size", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  render(<TerminalView sessionId={id} />);
  await act(async () => {});
  expect(constructed).toEqual([expect.objectContaining({ fontFamily: "JetBrains Mono, monospace", fontSize: 14 })]);
});

it("clears the link toast's timer on unmount", async () => {
  vi.useFakeTimers();
  try {
    const id = useSessions.getState().open({ quick: "a@b" });
    const { unmount } = render(<TerminalView sessionId={id} />);
    await act(async () => {}); // xterm is created once the font-load promise settles
    act(() => openLink());
    expect(screen.getByText("Opening links arrives later")).toBeInTheDocument();
    expect(vi.getTimerCount()).toBeGreaterThan(0);
    unmount();
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    vi.useRealTimers();
  }
});

describe("terminal theme", () => {
  const frame = (c: HTMLElement) => {
    const el = c.querySelector(".tv");
    if (!(el instanceof HTMLElement)) throw new Error("no .tv");
    return el;
  };
  beforeEach(() => {
    setTheme("dark");
    useSettings.setState({ termTheme: "follow" });
  });

  it("builds xterm with the resolved theme and follows the app theme live, without a refit", async () => {
    setTheme("light");
    const id = useSessions.getState().open({ quick: "a@b" });
    const { container } = render(<TerminalView sessionId={id} />);
    await act(async () => {}); // xterm is created once the font-load promise settles
    expect(constructed[0]?.theme).toBe(THEMES.light.xterm);
    expect(frame(container)).toHaveAttribute("data-term-scheme", "light");
    expect(frame(container).style.getPropertyValue("--term-bg")).toBe(THEMES.light.frame.bg);
    show(termHost(container), 800, 600);
    fit.mockClear();
    act(() => setTheme("dark"));
    expect(opts.theme).toBe(THEMES.dark.xterm);
    expect(frame(container)).toHaveAttribute("data-term-scheme", "dark");
    expect(frame(container).style.getPropertyValue("--term-bg")).toBe(THEMES.dark.frame.bg);
    act(() => setSetting({ termTheme: "dim" }));
    expect(opts.theme).toBe(THEMES.dim.xterm);
    expect(frame(container).style.getPropertyValue("--term-surface")).toBe(THEMES.dim.frame.surface);
    expect(fit).not.toHaveBeenCalled();
    expect(constructed).toHaveLength(1);
  });

  it("a host's pinned theme, taken at open, wins over the app theme and the Settings default", async () => {
    useHosts.setState({ hosts: [{ ...HOST, terminal: { ...EMPTY_TERM, theme: "hc-light" } }] });
    const id = useSessions.getState().open({ hostId: "h1" }, "db");
    useHosts.setState({ hosts: [{ ...HOST, terminal: { ...EMPTY_TERM, theme: "dim" } }] }); // edited after open
    const { container } = render(<TerminalView sessionId={id} />);
    await act(async () => {}); // xterm is created once the font-load promise settles
    expect(constructed[0]?.theme).toBe(THEMES["hc-light"].xterm);
    act(() => setTheme("light"));
    act(() => setSetting({ termTheme: "dark" }));
    expect(opts.theme).toBe(THEMES["hc-light"].xterm);
    expect(frame(container)).toHaveAttribute("data-term-scheme", "light");
  });
});

it("program titles from the terminal reach the session, and the listener is disposed on unmount", async () => {
  titleDisposed.mockReset();
  const id = useSessions.getState().open({ quick: "a@b" });
  useSessions.getState().markUp(id, "b");
  const { unmount } = render(<TerminalView sessionId={id} />);
  await act(async () => {}); // xterm is created once the font-load promise settles
  act(() => setTitle("vim \u202Eapp.toml"));
  expect(useSessions.getState().sessions[id]?.oscTitle).toBe("vim app.toml");
  expect(titleDisposed).not.toHaveBeenCalled();
  unmount();
  expect(titleDisposed).toHaveBeenCalledTimes(1);
});

it("Alt+arrow moves to the next pane of a split tab, but not in the alternate screen or a single pane", async () => {
  const a = useSessions.getState().open({ quick: "a@b" });
  render(<PaneTree tabId={a} />);
  await screen.findAllByRole("region", { name: "Terminal" });
  const alt = (key: string) => new KeyboardEvent("keydown", { key, altKey: true, cancelable: true });
  // A single pane: the shell gets Alt+arrow.
  expect(keyHandlers[0]?.(alt("ArrowRight"))).toBe(true);
  let b = "";
  act(() => void (b = splitPane(a, "row")));
  await vi.waitFor(() => expect(keyHandlers).toHaveLength(2));
  expect(usePanes.getState().focused[a]).toBe(b);
  const e = alt("ArrowLeft");
  expect(keyHandlers[1]?.(e)).toBe(false);
  expect(e.defaultPrevented).toBe(true);
  expect(usePanes.getState().focused[a]).toBe(a);
  // No pane on that side: the key goes to the shell.
  expect(keyHandlers[0]?.(alt("ArrowLeft"))).toBe(true);
  // A full-screen program owns the keys.
  buffer.active.type = "alternate";
  expect(keyHandlers[0]?.(alt("ArrowRight"))).toBe(true);
  expect(usePanes.getState().focused[a]).toBe(a);
});

it("marks keys, paste, text input and IME commits as the user's input (what broadcast may fan out), nothing else", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  render(<TerminalView sessionId={id} />);
  const region = await screen.findByRole("region", { name: "Terminal" });
  const settle = () => new Promise<void>((r) => queueMicrotask(r));
  expect(isUserInput(id, "x")).toBe(false);
  // A key that goes to the terminal: marked until the event's microtasks run.
  expect(keyHandlers[0]?.(new KeyboardEvent("keydown", { key: "a" }))).toBe(true);
  expect(isUserInput(id, "a")).toBe(true);
  await settle();
  expect(isUserInput(id, "a")).toBe(false);
  // An app shortcut does not reach the terminal and is not marked.
  keyHandlers[0]?.(new KeyboardEvent("keydown", { key: "k", ctrlKey: true, shiftKey: true }));
  expect(isUserInput(id, "k")).toBe(false);
  // Ctrl+Tab switches tabs (the ones in "+N" too): the app's, never a Tab sent to the shell.
  expect(keyHandlers[0]?.(new KeyboardEvent("keydown", { key: "Tab", ctrlKey: true }))).toBe(false);
  // New host, Settings and Browse files are the app's (A-06); plain Ctrl+N and Ctrl+E stay the shell's.
  for (const [key, shiftKey] of [
    ["N", true],
    [",", false],
    ["E", true],
  ] as const)
    expect(keyHandlers[0]?.(new KeyboardEvent("keydown", { key, ctrlKey: true, shiftKey }))).toBe(false);
  expect(keyHandlers[0]?.(new KeyboardEvent("keydown", { key: "n", ctrlKey: true }))).toBe(true);
  expect(keyHandlers[0]?.(new KeyboardEvent("keydown", { key: "e", ctrlKey: true }))).toBe(true);
  // Paste and text input go through real xterm listeners: see panes/paste.test.tsx.
  region.dispatchEvent(new CompositionEvent("compositionend", { data: "日本", bubbles: true }));
  await settle();
  expect(isUserInput(id, "\x1b[I")).toBe(false);
  expect(isUserInput(id, "日本")).toBe(true);
  expect(isUserInput(id, "日本")).toBe(false);
  // WebKit: a keyCode 229 keydown and the keyups after compositionend keep the commit match (ui-a I3).
  region.dispatchEvent(new CompositionEvent("compositionend", { data: "語", bubbles: true }));
  keyHandlers[0]?.(new KeyboardEvent("keydown", { key: "Process", keyCode: 229 }));
  keyHandlers[0]?.(new KeyboardEvent("keyup", { key: "Process", keyCode: 229 }));
  keyHandlers[0]?.(new KeyboardEvent("keydown", { key: "a", isComposing: true }));
  await settle();
  expect(isUserInput(id, "語")).toBe(true);
  // A real key after it ends the match.
  region.dispatchEvent(new CompositionEvent("compositionend", { data: "語", bubbles: true }));
  keyHandlers[0]?.(new KeyboardEvent("keydown", { key: "b" }));
  await settle();
  expect(isUserInput(id, "語")).toBe(false);
});

it("ctrl_shift_b_reaches_the_shell_with_tabs_on_top_and_the_app_with_tabs_on_the_left", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  render(<TerminalView sessionId={id} />);
  await screen.findByRole("region", { name: "Terminal" });
  const b = () => new KeyboardEvent("keydown", { key: "B", ctrlKey: true, shiftKey: true });
  act(() => setSetting({ tabMode: "top" }));
  expect(keyHandlers[0]?.(b())).toBe(true);
  act(() => setSetting({ tabMode: "left" }));
  expect(keyHandlers[0]?.(b())).toBe(false);
  act(() => setSetting({ tabMode: "top" }));
});

it("a pending IME commit match ends with the next key, or after a second", async () => {
  vi.useFakeTimers();
  try {
    const id = "s-ime";
    markComposed(id, "日本");
    markUserInput(id);
    await Promise.resolve();
    expect(isUserInput(id, "日本")).toBe(false);
    markComposed(id, "日本");
    vi.advanceTimersByTime(1000);
    expect(isUserInput(id, "日本")).toBe(false);
    markComposed(id, "日本");
    vi.advanceTimersByTime(999);
    expect(isUserInput(id, "日本")).toBe(true);
  } finally {
    vi.useRealTimers();
  }
});
