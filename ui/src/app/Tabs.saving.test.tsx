import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const { startOutputSave, stopOutputSave, pick } = vi.hoisted(() => ({
  startOutputSave: vi.fn(async (..._a: unknown[]) => null),
  stopOutputSave: vi.fn(async (..._a: unknown[]) => null),
  pick: vi.fn(async (..._a: unknown[]): Promise<string | null> => "/home/me/logs/prod.txt"),
}));
vi.mock("../bindings", async (orig) => ({
  ...(await orig<object>()),
  // Every other command the shell calls resolves to an empty list.
  commands: new Proxy(
    { startOutputSave, stopOutputSave },
    { get: (t, k) => (k in t ? t[k as keyof typeof t] : async () => []) },
  ),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: pick }));
vi.mock("../features/terminal/TerminalView", () => ({ TerminalView: () => <div /> }));
vi.mock("../features/hosts/HostsTab", () => ({ HostsTab: () => null }));
vi.mock("../features/hosts/Keychain", () => ({ Keychain: () => null }));
import { useLocalInfo } from "../features/local/local";
import { focusPane, splitPane } from "../features/panes/panes";
import { useSessions } from "../state/sessions";
import { setActive } from "../state/ui";
import { Shell } from "./App";

let prod = "";
beforeEach(() => {
  useSessions.setState({ sessions: {} });
  prod = useSessions.getState().open({ quick: "me@prod" }, "prod");
  useSessions.getState().markUp(prod, "b-prod");
  setActive(prod);
  useLocalInfo.setState({ info: { os: null, shell: "/bin/sh", home: "/home/me" } as never });
  startOutputSave.mockClear();
  stopOutputSave.mockClear();
});

it("Save output… asks where, saves from the Rust side, shows the strip and the tab's Saving tag; Stop ends it", async () => {
  render(<Shell />);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Save output…" }));
  expect(startOutputSave).toHaveBeenCalledWith("b-prod", "/home/me/logs/prod.txt");
  const strip = await screen.findByText(/Saving output to/);
  // The home folder reads as ~; the strip is a status, so it is announced.
  expect(strip).toHaveTextContent("Saving output to ~/logs/prod.txt");
  expect(strip.closest("[role=status]")).not.toBeNull();
  expect(screen.getByRole("tab", { name: /prod/ })).toHaveAccessibleName(/saving output/);
  expect(screen.getByRole("tab", { name: /prod/ })).toHaveTextContent("Saving");
  // The menu offers to stop while saving.
  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod/ }));
  expect(await screen.findByRole("menuitem", { name: "Stop saving output" })).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  await userEvent.click(screen.getByRole("button", { name: "Stop saving output" }));
  expect(stopOutputSave).toHaveBeenCalledWith("b-prod");
  expect(screen.queryByText(/Saving output to/)).toBeNull();
  expect(screen.getByRole("tab", { name: /prod/ })).not.toHaveTextContent("Saving");
});

it("a cancelled picker saves nothing; the session closing or the writer failing ends the Saving state", async () => {
  pick.mockResolvedValueOnce(null);
  render(<Shell />);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Save output…" }));
  expect(startOutputSave).not.toHaveBeenCalled();

  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Save output…" }));
  await screen.findByText(/Saving output to/);
  act(() => useSessions.getState().applyEvent(prod, { type: "SaveStopped", data: "Saving output stopped: disk full" }));
  expect(screen.queryByText(/Saving output to/)).toBeNull();
  expect(useSessions.getState().sessions[prod]?.warnings).toContain("Saving output stopped: disk full");

  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Save output…" }));
  await screen.findByText(/Saving output to/);
  act(() => useSessions.getState().applyEvent(prod, { type: "Closed", data: null }));
  expect(screen.queryByText(/Saving output to/)).toBeNull();
});

it("Save output… is greyed with a reason while the tab is not connected", async () => {
  const idle = useSessions.getState().open({ quick: "me@stg" }, "stg");
  render(<Shell />);
  fireEvent.contextMenu(screen.getByRole("tab", { name: /stg/ }));
  const item = await screen.findByRole("menuitem", { name: "Save output…" });
  expect(item).toHaveAttribute("aria-disabled", "true");
  expect(item).toHaveAccessibleDescription("Connect first.");
  expect(idle).toBeTruthy();
});

it("in a split tab, Save output… saves the focused pane, and the strip sits over that pane only", async () => {
  render(<Shell />);
  let other = "";
  act(() => void (other = splitPane(prod, "row")));
  act(() => useSessions.getState().markUp(other, "b-other"));
  act(() => focusPane(prod, other));
  fireEvent.contextMenu(screen.getByRole("tab", { name: /prod/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Save output…" }));
  expect(startOutputSave).toHaveBeenCalledWith("b-other", "/home/me/logs/prod.txt");
  const strip = await screen.findByText(/Saving output to/);
  expect(strip.closest("[data-pane]")).toHaveAttribute("data-pane", other);
  expect(useSessions.getState().sessions[prod]?.saving ?? null).toBeNull();
});
