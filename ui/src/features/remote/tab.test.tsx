import { render, screen } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the store modules import
vi.mock("@tauri-apps/api/core", () => ({ Channel: class {} }));
vi.mock("../../bindings", () => ({ commands: {}, GUAC_EVENT: "guac" }));
vi.mock("../terminal/TerminalView", () => ({ TerminalView: () => <div data-testid="terminal" /> }));
vi.mock("./RemoteView", () => ({
  RemoteView: ({ sessionId }: { sessionId: string }) => (
    <div data-testid={`rd-${sessionId}`}>
      <textarea className="rd-display" aria-label={`display ${sessionId}`} />
    </div>
  ),
}));
vi.mock("../rail/Rail", () => ({ Rail: () => null }));
vi.mock("../sidepane/SidePane", () => ({ SidePane: () => null }));
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { focusPane, usePanes } from "../panes/panes";
import { PaneTree } from "../panes/PaneTree";
import { TabMenu } from "../../app/TabMenu";

const RDP = {
  serverId: "srv",
  serverName: "Work desktops",
  dataSource: "postgresql",
  connectionId: "1",
  protocol: "rdp",
};

beforeEach(() => {
  useSessions.setState({ sessions: {} });
  usePanes.setState({ trees: {}, focused: {}, broadcast: {}, picking: null });
  useUi.setState({ active: "hosts", closeTab: () => {} });
});

it("a remote desktop tab shows its desktop, never a terminal", () => {
  const id = useSessions.getState().open({ remote: RDP }, "Office RDP");
  render(<PaneTree tabId={id} />);
  expect(screen.getByTestId(`rd-${id}`)).toBeInTheDocument();
  expect(screen.queryByTestId("terminal")).toBeNull();
});

it("its tab menu offers only what works for a remote desktop", async () => {
  const id = useSessions.getState().open({ remote: RDP }, "Office RDP");
  render(
    <TabMenu menu={{ id, byKey: false }} open onOpenChange={() => {}} pinned={[]} order={[id]} onClose={() => {}} />,
  );
  const names = (await screen.findAllByRole("menuitem")).map((m) =>
    m.textContent?.replace(/Ctrl.*|⌘.*|F11.*/, "").trim(),
  );
  // Pin too: a pinned remote tab is restored even with "pinned tabs only" (review M1).
  expect(names).toEqual([
    "Pin tab",
    "Full screen",
    "Pick for split view",
    "Close tab",
    "Close other tabs",
    "Close tabs to the right",
  ]);
});

it("focusing its pane puts the keys in the desktop's display, as a terminal pane's input", () => {
  const id = useSessions.getState().open({ remote: RDP }, "Office RDP");
  render(<PaneTree tabId={id} />);
  focusPane(id, id, true);
  expect(document.activeElement).toBe(screen.getByLabelText(`display ${id}`));
});

it("a remote desktop tab is never split into panes (one desktop per tab), and says why", async () => {
  const { splitPane, splitRefusal } = await import("../panes/panes");
  const id = useSessions.getState().open({ remote: RDP }, "Office RDP");
  render(<PaneTree tabId={id} />);
  expect(splitRefusal(id)).toBe("A remote desktop tab holds one desktop. Open another connection in its own tab.");
  expect(splitPane(id, "row")).toBe("");
  expect(Object.keys(useSessions.getState().sessions)).toHaveLength(1);
});
