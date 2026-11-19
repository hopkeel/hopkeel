import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the store module imports
vi.mock("@tauri-apps/api/core", () => ({ Channel: class {} }));
vi.mock("../../bindings", () => ({ commands: {} }));
vi.mock("../terminal/TerminalView", () => ({ TerminalView: () => <div /> }));
vi.mock("../rail/Rail", () => ({ Rail: () => null }));
import { useSessions } from "../../state/sessions";
import { PaneTree } from "../panes/PaneTree";
import { usePanes } from "../panes/panes";
import { addView, togglePane, useSidePane, WIDTH_DEFAULT } from "./useSidePane";
import { registerSideView, unregisterSideView } from "./views";

// jsdom has no layout: the canvas (.panes) is 1000 px wide, the pane its inline width.
const width = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetWidth");
beforeEach(() => {
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
    configurable: true,
    get(this: HTMLElement) {
      if (this.classList.contains("panes")) return 1000;
      return this.classList.contains("sp") ? Number.parseFloat(this.style.width) || 0 : 0;
    },
  });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  useSessions.setState({ sessions: {} });
  usePanes.setState({ trees: {}, focused: {}, broadcast: {}, picking: null });
  useSidePane.setState({ tabs: {} });
  registerSideView({ id: "t.view", title: "View", order: 1, render: () => null });
});
afterEach(() => {
  if (width) Object.defineProperty(HTMLElement.prototype, "offsetWidth", width);
  vi.unstubAllGlobals();
  unregisterSideView("t.view");
});

it("the side pane's room includes the real canvas of the pane layout, so it keeps its width", () => {
  const a = useSessions.getState().open({ hostId: "h1" }, "web");
  const ctx = { tabId: a, hostId: "h1", backendId: null, route: null };
  act(() => {
    togglePane(ctx);
    addView(ctx, "t.view");
  });
  const { container } = render(<PaneTree tabId={a} />);
  // Room 1000 + 640: nothing to give up. Without the canvas the room is the pane alone and it shrinks.
  expect(container.querySelector<HTMLElement>(".sp")?.style.width).toBe(`${WIDTH_DEFAULT}px`);
});
