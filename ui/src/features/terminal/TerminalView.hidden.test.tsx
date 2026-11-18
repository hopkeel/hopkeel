import { act, render } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

const fit = vi.fn();
let roCb: () => void = () => {};
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    unicode = { activeVersion: "" };
    options = {};
    cols = 80;
    rows = 24;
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
// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the view calls
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));
vi.mock("@xterm/addon-webgl", () => ({
  WebglAddon: class {
    onContextLoss() {}
  },
}));
vi.mock("./useSession", () => ({ useSession: () => {} }));
import { useSessions } from "../../state/sessions";
import { toggleRail } from "../../state/ui";
import { TerminalView } from "./TerminalView";

beforeEach(() => {
  fit.mockReset();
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
  await new Promise((r) => setTimeout(r, 10));
  roCb();
  expect(fit).not.toHaveBeenCalled();
  const host = container.querySelector(".tv-term") as HTMLElement;
  Object.defineProperty(host, "clientWidth", { value: 800 });
  Object.defineProperty(host, "clientHeight", { value: 600 });
  roCb();
  expect(fit).toHaveBeenCalledTimes(1);
});

it("refits when the rail toggles", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  const { container } = render(<TerminalView sessionId={id} />);
  await vi.waitFor(() => expect(roCb).not.toBeNull());
  await new Promise((r) => setTimeout(r, 10));
  const host = container.querySelector(".tv-term") as HTMLElement;
  Object.defineProperty(host, "clientWidth", { value: 800 });
  Object.defineProperty(host, "clientHeight", { value: 600 });
  fit.mockClear();
  act(() => toggleRail());
  expect(fit).toHaveBeenCalledTimes(1);
});

it("does not fit on rail toggle while the host is hidden (0x0)", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  render(<TerminalView sessionId={id} />);
  await new Promise((r) => setTimeout(r, 10));
  fit.mockClear();
  act(() => toggleRail());
  expect(fit).not.toHaveBeenCalled();
});
