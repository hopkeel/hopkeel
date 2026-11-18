import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const fit = vi.fn();
const refresh = vi.fn();
let lose: () => void = () => {};
let roCb: () => void = () => {};
let opts: Record<string, unknown> = {};
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    unicode = { activeVersion: "" };
    options: Record<string, unknown> = {};
    constructor(o: Record<string, unknown>) {
      this.options = { ...o };
      opts = this.options;
    }
    cols = 80;
    rows = 24;
    refresh = refresh;
    loadAddon() {}
    open() {}
    attachCustomKeyEventHandler() {}
    dispose() {}
    onResize() {
      return { dispose() {} };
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
vi.mock("./useSession", () => ({ useSession: () => {} }));
import { useSessions } from "../../state/sessions";
import { toggleRail } from "../../state/ui";
import { TerminalView } from "./TerminalView";

const termHost = (c: HTMLElement) => {
  const el = c.querySelector(".tv-term");
  if (!(el instanceof HTMLElement)) throw new Error("no .tv-term");
  return el;
};

beforeEach(() => {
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
  s.markUp(id);
  const { container } = render(<TerminalView sessionId={id} />);
  expect(screen.queryByLabelText("Connection chain")).toBeNull();
  expect(container.querySelector(".tv footer")).toBeNull(); // the rail keeps its own footer
});

it("session warnings: announced, dismissible, shown again for a new one, and never in the way of clicks", async () => {
  const s = useSessions.getState();
  const id = s.open({ quick: "db" });
  s.markUp(id);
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

it("applies the host's resolved settings when the session opens, refitting only a visible terminal", async () => {
  const s = useSessions.getState();
  const id = s.open({ hostId: "h1" });
  const { container } = render(<TerminalView sessionId={id} />);
  await act(async () => {}); // xterm is created once the font-load promise settles
  expect(opts).toMatchObject({ fontFamily: "JetBrains Mono, monospace", fontSize: 14 });
  fit.mockClear();
  refresh.mockClear();
  // Opened while the tab is hidden: options change, but a 0x0 host is never fitted.
  await act(async () =>
    s.markUp(id, { font_family: "Fira Code", font_size: 40, theme: "nope", encoding: null, term: null }),
  );
  expect(opts).toMatchObject({ fontFamily: "Fira Code, JetBrains Mono, monospace", fontSize: 32 });
  expect(opts.theme).toMatchObject({ background: "#0B0D10" });
  expect(fit).not.toHaveBeenCalled();
  // Shown: fit with the new cell size, and the first fit after hidden repaints every row (Task 23).
  const host = termHost(container);
  show(host, 800, 600);
  roCb();
  expect(fit).toHaveBeenCalledTimes(1);
  expect(refresh).toHaveBeenCalledWith(0, 23);
  // A later change while visible refits at once (Task 18), without a forced repaint.
  fit.mockClear();
  refresh.mockClear();
  await act(async () => s.markUp(id, { font_family: null, font_size: 12, theme: null, encoding: null, term: null }));
  expect(opts).toMatchObject({ fontFamily: "JetBrains Mono, monospace", fontSize: 12 });
  expect(fit).toHaveBeenCalledTimes(1);
  expect(refresh).not.toHaveBeenCalled();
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
