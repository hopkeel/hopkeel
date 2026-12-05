import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { row } from "./testRows";

const { commands, rows } = vi.hoisted(() => {
  const list: { current: unknown[] } = { current: [] };
  return {
    rows: list,
    commands: {
      listTunnels: vi.fn(async () => list.current),
      startTunnel: vi.fn(async () => "run1"),
      stopTunnel: vi.fn(async () => null),
      listHosts: vi.fn(async () => []),
    },
  };
});
vi.mock("../../bindings", () => ({ commands, TUNNEL_EVENT: "tunnel" }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
  },
}));
import { PublicBindConfirm } from "./PublicBindConfirm";
import { TunnelsTab } from "./TunnelsTab";

it("TunnelsTab filters Running and Errors", async () => {
  rows.current = [
    row({ id: "a", label: "pg", state: "up", run_id: "r1", up: 7_000_000, down: 31_000_000 }),
    row({ id: "b", label: "web", kind: "remote", state: "error", error: "Server refused the remote port" }),
    row({ id: "c", label: "socks", kind: "dynamic", target_host: null, target_port: null }),
  ];
  render(<TunnelsTab />);
  const table = await screen.findByRole("table");
  expect(within(table).getAllByRole("row")).toHaveLength(4);
  expect(screen.getByText(/Starting a tunnel connects its host quietly in the background/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Running 1" }));
  expect(screen.getByRole("button", { name: "Running 1" })).toHaveAttribute("aria-pressed", "true");
  expect(within(table).getAllByRole("row")).toHaveLength(2);
  // Visible "Stop", its object in the name (B-M3).
  expect(within(table).getByRole("button", { name: "Stop pg" })).toHaveTextContent("Stop");
  expect(within(table).getByText("↓ 31 MB ↑ 7.0 MB")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Errors 1" }));
  expect(within(table).getAllByRole("row")).toHaveLength(2);
  expect(within(table).getByText("Server refused the remote port")).toBeInTheDocument();
  await userEvent.click(within(table).getByRole("button", { name: "Retry web" }));
  expect(commands.startTunnel).toHaveBeenCalledWith("b", "h1", false, expect.anything());
  await userEvent.click(screen.getByRole("button", { name: "All 3" }));
  expect(within(table).getAllByRole("row")).toHaveLength(4);
});

it("public bind asks for confirmation", async () => {
  commands.startTunnel.mockClear();
  rows.current = [row({ id: "p", bind_addr: "0.0.0.0" })];
  render(
    <>
      <TunnelsTab />
      <PublicBindConfirm />
    </>,
  );
  await screen.findByText("0.0.0.0:15432 → 127.0.0.1:5432");
  await userEvent.click(screen.getByRole("button", { name: "Start pg" }));
  const dlg = await screen.findByRole("dialog");
  expect(dlg).toHaveTextContent("Listen on all networks?");
  expect(dlg).toHaveTextContent("Anyone who can reach this computer can use this tunnel.");
  expect(commands.startTunnel).not.toHaveBeenCalled();
  await userEvent.click(within(dlg).getByRole("button", { name: "Listen on all networks" }));
  expect(commands.startTunnel).toHaveBeenCalledWith("p", "h1", true, expect.anything());
});

it("an up tunnel shows its warning (host key not saved) on its row", async () => {
  rows.current = [row({ id: "w", state: "up", run_id: "r9", error: "the accepted host key was not saved: disk full" })];
  render(<TunnelsTab />);
  const note = await screen.findByText("the accepted host key was not saved: disk full");
  expect(note).toHaveClass("warn-text");
  expect(screen.getByRole("button", { name: "Stop pg" })).toBeInTheDocument();
});

it("a list that fails to load says so", async () => {
  commands.listTunnels.mockRejectedValueOnce({ kind: "Locked", message: "the vault is locked", details: null });
  render(<TunnelsTab />);
  expect(await screen.findByRole("alert")).toHaveTextContent("Tunnels could not be loaded: the vault is locked");
});

it("a tunnel row's context menu offers its button's verb, from a right-click or Shift+F10 on the button (A-09)", async () => {
  rows.current = [row({ id: "a", label: "pg", state: "up", run_id: "r1" }), row({ id: "b", label: "web" })];
  render(<TunnelsTab />);
  // The listing loads after the store's previous rows: right-click the row once both show.
  await screen.findByRole("button", { name: "Start web" });
  const stop = screen.getByRole("button", { name: "Stop pg" });
  fireEvent.contextMenu(stop.closest("tr") ?? stop);
  const menu = await screen.findByRole("menu", { name: "Actions for tunnel pg" });
  expect(
    within(menu)
      .getAllByRole("menuitem")
      .map((i) => i.textContent),
  ).toEqual(["Stop"]);
  await userEvent.keyboard("{Escape}");
  screen.getByRole("button", { name: "Start web" }).focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  await userEvent.click(await screen.findByRole("menuitem", { name: "Start" }));
  expect(commands.startTunnel).toHaveBeenCalled();
});

it("a tunnel row's menu edits the tunnel (its host's or folder's Tunnels) and its host", async () => {
  const { useHosts } = await import("../../state/hosts");
  const { useUi } = await import("../../state/ui");
  const { host } = await import("../../extensions/testManifest");
  useHosts.setState({
    hosts: [host({ id: "h1", label: "db-1" })],
    // why: only id and read_only matter to the edit items
    vaults: [{ id: "v", role: "owner", read_only: false } as never],
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null });
  rows.current = [row({ id: "a", label: "pg" }), row({ id: "f", label: "web", folder: ["prod"] })];
  render(<TunnelsTab />);
  const table = await screen.findByRole("table");
  const [, pg, web] = within(table).getAllByRole("row");
  fireEvent.contextMenu(pg as HTMLElement);
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit tunnel…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [], section: "tunnels" });
  fireEvent.contextMenu(pg as HTMLElement);
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
  fireEvent.contextMenu(web as HTMLElement);
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit tunnel…" }));
  expect(useUi.getState().editor).toEqual({ kind: "folder", folder: ["prod"] });
});
