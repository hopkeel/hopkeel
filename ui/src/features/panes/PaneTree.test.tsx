import { act, fireEvent, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { beforeEach, expect, it, vi } from "vitest";

// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the store module imports
vi.mock("@tauri-apps/api/core", () => ({ Channel: class {} }));
vi.mock("../../bindings", () => ({ commands: {} }));
const life = vi.hoisted(() => ({ mounts: [] as string[], unmounts: [] as string[] }));
vi.mock("../terminal/TerminalView", () => ({
  TerminalView: ({ sessionId }: { sessionId: string }) => {
    useEffect(() => {
      life.mounts.push(sessionId);
      return () => void life.unmounts.push(sessionId);
    }, [sessionId]);
    return (
      <div data-testid={`term-${sessionId}`}>
        <textarea className="xterm-helper-textarea" aria-label={`input ${sessionId}`} />
      </div>
    );
  },
}));
vi.mock("../rail/Rail", () => ({ Rail: () => null }));
vi.mock("../sidepane/SidePane", () => ({ SidePane: () => null }));
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { closePane, leaves, movePane, splitPane, treeFor, usePanes, type PaneNode } from "./panes";
import { PaneTree } from "./PaneTree";

beforeEach(() => {
  life.mounts.length = 0;
  life.unmounts.length = 0;
  useSessions.setState({ sessions: {} });
  usePanes.setState({ trees: {}, focused: {}, broadcast: {}, picking: null });
  useUi.setState({ active: "hosts", closeTab: () => {} });
});

it("splitting, moving and closing panes never remounts a surviving terminal", () => {
  const a = useSessions.getState().open({ hostId: "h1" }, "web");
  render(<PaneTree tabId={a} />);
  // A single pane looks as before: no pane header.
  expect(screen.queryByRole("button", { name: /Close pane/ })).toBeNull();
  let b = "";
  let c = "";
  act(() => void (b = splitPane(a, "row")));
  act(() => void (c = splitPane(a, "column")));
  act(() => movePane(a, a, c, "bottom"));
  act(() => closePane(a, b));
  expect(life.mounts.sort()).toEqual([a, b, c].sort());
  expect(life.unmounts).toEqual([b]);
  expect(leaves(treeFor(a) as PaneNode)).toEqual([c, a]);
});

it("drag a pane header onto another pane's edge to rearrange it", () => {
  const a = useSessions.getState().open({ hostId: "h1" }, "web");
  const b = splitPane(a, "row");
  render(<PaneTree tabId={a} />);
  const data = new Map<string, string>();
  const dataTransfer = {
    setData: (k: string, v: string) => void data.set(k, v),
    getData: (k: string) => data.get(k) ?? "",
    types: [] as string[],
    effectAllowed: "",
    dropEffect: "",
  };
  const headers = screen.getAllByRole("group");
  const [paneA, paneB] = headers;
  if (!paneA || !paneB) throw new Error("two panes expected");
  // b's header dragged onto a's left edge.
  vi.spyOn(paneA, "getBoundingClientRect").mockReturnValue({
    left: 0,
    top: 0,
    width: 400,
    height: 300,
    right: 400,
    bottom: 300,
  } as DOMRect);
  const handle = paneB.querySelector("[draggable=true]");
  if (!handle) throw new Error("drag handle expected");
  fireEvent.dragStart(handle, { dataTransfer });
  dataTransfer.types = [...data.keys()];
  fireEvent.dragOver(paneA, { dataTransfer, clientX: 10, clientY: 150 });
  fireEvent.drop(paneA, { dataTransfer, clientX: 10, clientY: 150 });
  expect(leaves(treeFor(a) as PaneNode)).toEqual([b, a]);
  expect(life.unmounts).toEqual([]);
});

it("each split pane has a header with its title and a close button, and focus follows a click", () => {
  const a = useSessions.getState().open({ hostId: "h1" }, "web");
  const b = splitPane(a, "row", { hostId: "h2" }, "db");
  render(<PaneTree tabId={a} />);
  expect(screen.getByRole("group", { name: "web" })).toBeInTheDocument();
  expect(screen.getByRole("group", { name: "db" })).toBeInTheDocument();
  expect(usePanes.getState().focused[a]).toBe(b);
  fireEvent.pointerDown(screen.getByTestId(`term-${a}`));
  expect(usePanes.getState().focused[a]).toBe(a);
  fireEvent.click(screen.getByRole("button", { name: "Close pane db" }));
  expect(useSessions.getState().sessions[b]).toBeUndefined();
  // Focus moves into the pane that takes over, not to the page.
  expect(document.activeElement).toBe(screen.getByRole("textbox", { name: `input ${a}` }));
});
