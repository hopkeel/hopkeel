import { act, render } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

// R-11/P-02: a chatty session must re-render only its own view. Render counts come from stubs at
// module boundaries: Rail is rendered by every TerminalView and by HostsTab, so its count per tabId
// is the count of its parent's renders; HostTable is the Hosts list.
const renders: Record<string, number> = {};
const count = (k: string) => void (renders[k] = (renders[k] ?? 0) + 1);

vi.mock("../features/tunnels/TunnelHost", () => ({ TunnelHost: () => null }));
vi.mock("../features/vaults/SyncHost", () => ({ SyncHost: () => null }));
vi.mock("../features/remote/RemoteHost", () => ({ RemoteHost: () => null }));
vi.mock("../bindings", () => ({
  // Every command the shell's children call resolves to an empty list.
  commands: new Proxy({}, { get: () => async () => [] }),
}));
vi.mock("../features/rail/Rail", () => ({
  Rail: ({ tabId }: { tabId: string }) => {
    count(`rail:${tabId}`);
    return null;
  },
}));
vi.mock("../features/hosts/HostTable", () => ({
  guardExternalDrops: () => () => {},
  HostTable: () => {
    count("hostTable");
    return null;
  },
}));
vi.mock("../features/terminal/useSession", () => ({ useSession: () => {} }));
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    unicode = { activeVersion: "" };
    options = {};
    buffer = { active: { type: "normal" }, onBufferChange: () => ({ dispose() {} }) };
    cols = 80;
    rows = 24;
    refresh() {}
    loadAddon() {}
    open() {}
    attachCustomKeyEventHandler() {}
    dispose() {}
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
    dispose() {}
  },
}));
import { useSessions } from "../state/sessions";
import { Shell } from "./App";

beforeEach(() => {
  useSessions.setState({ sessions: {} });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});

it("a progress event for session A does not re-render session B's view or the Hosts list", async () => {
  const s = useSessions.getState();
  const a = s.open({ quick: "a@a" }, "A");
  const b = s.open({ quick: "b@b" }, "B");
  render(<Shell />);
  await act(async () => {}); // xterm creation and the hosts refresh settle
  for (const k of Object.keys(renders)) delete renders[k];

  act(() => s.applyEvent(a, { type: "Progress", data: { hop_index: 0, label: "a", state: { type: "Up" } } }));
  act(() => s.applyEvent(a, { type: "Warning", data: "slow" }));

  expect(renders[`rail:${a}`]).toBeGreaterThan(0); // A's own view does update
  expect(renders[`rail:${b}`]).toBeUndefined();
  expect(renders["rail:hosts"]).toBeUndefined();
  expect(renders.hostTable).toBeUndefined();
});

it("a session going up still re-renders the Hosts list (its connected set changed)", async () => {
  const s = useSessions.getState();
  const a = s.open({ hostId: "h1" }, "A");
  render(<Shell />);
  await act(async () => {});
  for (const k of Object.keys(renders)) delete renders[k];
  act(() => s.markUp(a, "b"));
  expect(renders.hostTable).toBeGreaterThan(0);
});
