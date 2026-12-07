import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../features/terminal/TerminalView", () => ({ TerminalView: () => <textarea className="xterm" /> }));
vi.mock("../features/hosts/HostsTab", () => ({ HostsTab: () => null }));
vi.mock("../features/hosts/Keychain", () => ({ Keychain: () => null }));
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { showEditor, useUi } from "../state/ui";
import { Shell } from "./App";

const open = (quick: string) => useSessions.getState().open({ quick });

beforeEach(() => {
  useSessions.setState({ sessions: {} });
  useHosts.setState({ hosts: [] });
  useUi.setState({ railOpen: true, active: "hosts" });
});

it("shows a status dot per session state", () => {
  const up = open("up@h"),
    failed = open("bad@h"),
    closed = open("old@h");
  open("wait@h");
  const s = useSessions.getState();
  s.markUp(up, "b");
  s.fail(failed, { kind: "Ssh", message: "refused" });
  s.applyEvent(closed, { type: "Closed", data: { reason: "Session ended", hop: null } });
  render(<Shell />);
  const tabs = screen.getByRole("tablist");
  expect(within(tabs).getByRole("img", { name: "Connected" })).toBeInTheDocument();
  expect(within(tabs).getByRole("img", { name: "Connecting" })).toBeInTheDocument();
  expect(within(tabs).getByRole("img", { name: "Failed" })).toBeInTheDocument();
  expect(within(tabs).getByRole("img", { name: "Closed" })).toBeInTheDocument();
  expect(screen.getByRole("tab", { name: /wait@h/ })).toHaveAccessibleName("Connecting wait@h");
});

it("Hosts has no close button, the active tab has one, and it closes the tab", async () => {
  open("a@b");
  render(<Shell />);
  expect(screen.queryByRole("button", { name: /close hosts/i })).toBeNull();
  await userEvent.click(screen.getByRole("tab", { name: /a@b/ }));
  expect(screen.getByRole("tab", { name: /a@b/ })).toHaveAttribute("aria-selected", "true");
  // A-08 title-bar spec (B-M4): a 30 px target with a 16 px icon.
  expect(screen.getByRole("button", { name: "Close a@b" })).toHaveClass("ibtn-bar");
  expect(screen.getByRole("button", { name: "Close a@b" }).querySelector("svg")).toHaveAttribute("width", "16");
  await userEvent.click(screen.getByRole("button", { name: "Close a@b" }));
  expect(screen.queryByRole("tab", { name: /a@b/ })).toBeNull();
  expect(useSessions.getState().sessions).toEqual({});
});

it("shows an env tag from the host's tags", () => {
  useHosts.setState({
    hosts: [{ id: "h1", label: "db", tags: ["production"] } as never], // why: only id and tags are read
  });
  useSessions.getState().open({ hostId: "h1" }, "db");
  render(<Shell />);
  expect(screen.getByRole("tab", { name: "Connecting db PROD" })).toBeInTheDocument();
  expect(screen.getByText("PROD")).toBeInTheDocument();
});

it("Ctrl+W closes the active tab but not Hosts; in the terminal only Ctrl+Shift+W does", async () => {
  open("a@b");
  open("c@d");
  useUi.setState({ active: "hosts" }); // opening focused c@d; start on Hosts
  render(<Shell />);
  await userEvent.keyboard("{Control>}w{/Control}");
  expect(screen.getByRole("tab", { name: /Hosts/ })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("tab", { name: /c@d/ }));
  await userEvent.keyboard("{Control>}w{/Control}");
  expect(screen.queryByRole("tab", { name: /c@d/ })).toBeNull();
  await userEvent.click(screen.getByRole("tab", { name: /a@b/ }));
  const term = screen.getByRole("textbox");
  term.focus();
  await userEvent.keyboard("{Control>}w{/Control}");
  expect(screen.getByRole("tab", { name: /a@b/ })).toBeInTheDocument();
  await userEvent.keyboard("{Control>}{Shift>}w{/Shift}{/Control}");
  expect(screen.queryByRole("tab", { name: /a@b/ })).toBeNull();
});

// Second pass B-I4: the flyover is non-modal, so OPEN_DIALOG never guards it; Ctrl+W typed in an editor must not
// close the tab underneath.
it("Ctrl+W pressed inside the editor flyover does not close the tab", async () => {
  const id = open("c@d");
  render(<Shell />);
  await userEvent.click(screen.getByRole("tab", { name: /c@d/ }));
  act(() => showEditor({ kind: "identity", id: null }));
  (await screen.findByLabelText("Name")).focus();
  await userEvent.keyboard("{Control>}w{/Control}");
  expect(screen.getByRole("tab", { name: /c@d/ })).toBeInTheDocument();
  expect(useSessions.getState().sessions[id]).toBeDefined();
  act(() => showEditor(null));
});

it("route card shows the hops from progress on focus and hides on Escape", async () => {
  const id = open("db");
  const s = useSessions.getState();
  s.applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "bastion", state: { type: "Up" } } });
  s.applyEvent(id, { type: "Progress", data: { hop_index: 1, label: "db", state: { type: "Authenticating" } } });
  render(<Shell />);
  const tab = screen.getByRole("tab", { name: /db/ });
  expect(screen.queryByRole("group", { name: "Route" })).toBeNull();
  act(() => tab.focus());
  const card = screen.getByRole("group", { name: "Route" });
  expect(tab).toHaveAttribute("aria-describedby", `${card.id}-text`);
  expect(card).toHaveTextContent("Connecting · hop 2");
  expect(card).not.toHaveTextContent(" of ");
  expect(within(card).getByText("bastion")).toBeInTheDocument();
  expect(within(card).getByText("Connected")).toBeInTheDocument();
  expect(within(card).getByText("Authenticating")).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  expect(screen.queryByRole("group", { name: "Route" })).toBeNull();
  expect(tab).not.toHaveAttribute("aria-describedby");
});

it("route card opens on hover, closes on unhover, and Esc dismisses it with focus elsewhere", async () => {
  const id = open("db");
  useSessions.getState().markUp(id, "b");
  render(<Shell />);
  const tab = screen.getByRole("tab", { name: /db/ });
  await userEvent.hover(tab);
  expect(screen.getByRole("group", { name: "Route" })).toHaveTextContent("Connected · direct");
  await userEvent.unhover(tab);
  expect(screen.queryByRole("group", { name: "Route" })).toBeNull();
  await userEvent.hover(tab);
  expect(document.activeElement).toBe(document.body);
  await userEvent.keyboard("{Escape}");
  expect(screen.queryByRole("group", { name: "Route" })).toBeNull();
});

it("the route card of a direct connection has only its status line; a multi-hop route keeps the hop line", async () => {
  const direct = useSessions.getState().open({ quick: "root@edge" }, "edge");
  useSessions
    .getState()
    .applyEvent(direct, { type: "Progress", data: { hop_index: 0, label: "edge", state: { type: "Up" } } });
  useSessions.getState().markUp(direct, "b");
  const multi = open("db");
  const s = useSessions.getState();
  s.applyEvent(multi, { type: "Progress", data: { hop_index: 0, label: "bastion", state: { type: "Up" } } });
  s.applyEvent(multi, { type: "Progress", data: { hop_index: 1, label: "db-host", state: { type: "Up" } } });
  s.markUp(multi, "b");
  render(<Shell />);
  await userEvent.hover(screen.getByRole("tab", { name: /edge/ }));
  expect(screen.getByRole("group", { name: "Route" }).textContent).toBe("Connected · direct");
  await userEvent.hover(screen.getByRole("tab", { name: /db/ }));
  const card = screen.getByRole("group", { name: "Route" });
  expect(card).toHaveTextContent("Connected through 1 jump");
  expect(card).toHaveTextContent("bastion");
  expect(card.querySelector(".route-line")).not.toBeNull();
});

it("the pill and the + button open the palette", async () => {
  const onOpen = vi.fn();
  render(<Shell onOpenPalette={onOpen} />);
  await userEvent.click(screen.getByRole("button", { name: "Search or connect" }));
  await userEvent.click(screen.getByRole("button", { name: "New tab" }));
  expect(onOpen).toHaveBeenCalledTimes(2);
  expect(screen.getByText("Ctrl+K")).toBeInTheDocument();
});

it("the rail toggle reflects and changes railOpen", async () => {
  render(<Shell />);
  const btn = screen.getByRole("button", { name: "Rail" });
  expect(btn).toHaveAttribute("aria-pressed", "true");
  await userEvent.click(btn);
  expect(useUi.getState().railOpen).toBe(false);
  expect(btn).toHaveAttribute("aria-pressed", "false");
});

it("while the editor flyover is open the rail toggle is off and says why", () => {
  useUi.setState({ railOpen: true });
  render(<Shell />);
  act(() => showEditor({ kind: "folder", folder: ["prod"] }));
  const btn = screen.getByRole("button", { name: "Rail" });
  expect(btn).toBeDisabled();
  expect(btn).toHaveAttribute("title", "Rail (Close the editor to show the rail)");
  act(() => showEditor(null));
  expect(btn).toBeEnabled();
  expect(btn).toHaveAttribute("aria-pressed", "true");
});

it("P66: Views and Rail are 30 px icon-only toggles with their tooltips", () => {
  render(<Shell />);
  for (const [name, title] of [
    ["Views", "Views (side pane)"],
    ["Rail", "Rail (⌘I / Ctrl+Alt+I)"],
  ]) {
    const b = screen.getByRole("button", { name });
    expect(b).toHaveTextContent("");
    expect(b).toHaveAttribute("title", title);
    expect(b).toHaveAttribute("aria-pressed");
    expect(b).toHaveClass("ibtn-bar");
    expect(b.querySelector("svg")).toHaveAttribute("width", "16");
  }
});

it("a_settings_button_is_always_in_the_title_bar_and_opens_settings", async () => {
  render(<Shell />);
  const gear = screen.getByRole("button", { name: /^Settings/ });
  expect(gear).toHaveAttribute("aria-pressed", "false");
  await userEvent.click(gear);
  expect(useUi.getState().active).toBe("tool:settings");
});
