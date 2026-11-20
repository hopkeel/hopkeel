import { act, fireEvent, render, screen } from "@testing-library/react";
import { useEffect, useState } from "react";
import { beforeEach, expect, it, vi } from "vitest";

// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the store module imports
vi.mock("@tauri-apps/api/core", () => ({ Channel: class {} }));
const sftp = vi.hoisted(() => ({ open: vi.fn(), close: vi.fn() }));
vi.mock("../../bindings", () => ({ commands: { sftpOpen: sftp.open, sftpClose: sftp.close } }));
const life = vi.hoisted(() => ({
  mounts: [] as string[],
  unmounts: [] as string[],
  renders: {} as Record<string, number>,
}));
vi.mock("../terminal/TerminalView", () => ({
  TerminalView: ({ sessionId }: { sessionId: string }) => {
    life.renders[sessionId] = (life.renders[sessionId] ?? 0) + 1;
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
import { TabMenu } from "../../app/TabMenu";
import { useSftpSession } from "../files/useSftp";
import { useSideCtx } from "../sidepane/useSidePane";
import { focusPane } from "./panes";

beforeEach(() => {
  life.mounts.length = 0;
  life.unmounts.length = 0;
  life.renders = {};
  sftp.open
    .mockReset()
    .mockImplementation(async () => ({ id: `sftp${sftp.open.mock.calls.length}`, home: "/", warning: null }));
  sftp.close.mockReset().mockResolvedValue(null);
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

it("one pane's session events re-render that pane only, not the others (R-11)", () => {
  const a = useSessions.getState().open({ hostId: "h1" }, "web");
  const b = splitPane(a, "row");
  render(<PaneTree tabId={a} />);
  const before = { ...life.renders };
  // b is focused (the split focuses it): its events must not re-render the tab, and so not a's pane.
  act(() => useSessions.getState().applyEvent(b, { type: "Warning", data: "w" }));
  act(() => useSessions.getState().applyEvent(a, { type: "Warning", data: "w" }));
  expect(life.renders[a]).toBe(before[a]);
  expect(life.renders[b]).toBe(before[b]);
  // A title change re-renders only that pane (its header).
  act(() =>
    useSessions.setState((st) => {
      const x = st.sessions[b];
      return x ? { sessions: { ...st.sessions, [b]: { ...x, title: "web 2" } } } : st;
    }),
  );
  expect(life.renders[a]).toBe(before[a]);
  expect(screen.getByRole("group", { name: "web 2" })).toBeInTheDocument();
});

function Files({ tab }: { tab: string }) {
  const ctx = useSideCtx(tab);
  useSftpSession(tab, ctx.hostId, ctx.route);
  return null;
}
const flush = () => act(() => new Promise((r) => setTimeout(r, 0)));

it("Files keeps its SFTP session while focus moves between panes on the same host, and switches on a host change", async () => {
  const st = useSessions.getState();
  const a = st.open({ hostId: "h1" }, "web");
  const b = splitPane(a, "row");
  const c = splitPane(a, "row", { hostId: "h2" }, "db");
  act(() => {
    st.markUp(a, "back-a");
    st.markUp(b, "back-b");
    st.markUp(c, "back-c");
    focusPane(a, a);
  });
  render(<Files tab={a} />);
  await flush();
  expect(sftp.open.mock.calls).toEqual([[{ Session: "back-a" }]]);
  act(() => focusPane(a, b));
  await flush();
  expect(sftp.open).toHaveBeenCalledTimes(1);
  expect(sftp.close).not.toHaveBeenCalled();
  // Another host: the route follows the focused pane.
  act(() => focusPane(a, c));
  await flush();
  expect(sftp.close).toHaveBeenCalledTimes(1);
  expect(sftp.open.mock.calls[1]).toEqual([{ Session: "back-c" }]);
  // Back to h1 through b: the route is now b's (a was not the route any more).
  act(() => focusPane(a, b));
  await flush();
  expect(sftp.open.mock.calls[2]).toEqual([{ Session: "back-b" }]);
});

function Menu({ tab }: { tab: string }) {
  const [open, setOpen] = useState(true);
  return (
    <TabMenu
      menu={{ id: tab, byKey: false }}
      open={open}
      onOpenChange={setOpen}
      pinned={[]}
      order={[tab]}
      onClose={() => {}}
    />
  );
}

it("Close pane in the tab menu moves focus into the pane that takes over", async () => {
  const a = useSessions.getState().open({ hostId: "h1" }, "web");
  const b = splitPane(a, "row");
  render(
    <>
      <span>
        <button id={`tab-${a}`}>tab</button>
      </span>
      <PaneTree tabId={a} />
      <Menu tab={a} />
    </>,
  );
  fireEvent.click(await screen.findByRole("menuitem", { name: "Close pane" }));
  expect(useSessions.getState().sessions[b]).toBeUndefined();
  await vi.waitFor(() => expect(document.activeElement).toBe(screen.getByRole("textbox", { name: `input ${a}` })));
});

it("a pane header's right-click opens its ⋯ menu's moves, leaving out the sides with no pane (A-09)", async () => {
  const a = useSessions.getState().open({ hostId: "h1" }, "web");
  splitPane(a, "row", { hostId: "h2" }, "db");
  render(<PaneTree tabId={a} />);
  const head = screen.getByRole("group", { name: "web" }).querySelector(".pane-head");
  if (!head) throw new Error("no pane header");
  fireEvent.contextMenu(head);
  const items = await screen.findAllByRole("menuitem");
  expect(items.map((i) => i.textContent)).toEqual(["Move right"]);
});
