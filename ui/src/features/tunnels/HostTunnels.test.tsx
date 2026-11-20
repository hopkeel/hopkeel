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
      saveTunnel: vi.fn(async () => "new1"),
      startTunnel: vi.fn(async () => "run1"),
      stopTunnel: vi.fn(async () => null),
      deleteTunnel: vi.fn(async () => null),
    },
  };
});
vi.mock("../../bindings", () => ({ commands, TUNNEL_EVENT: "tunnel" }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
  },
}));
import { HostTunnels } from "./HostTunnels";

it("HostTunnels shows inherited tunnel with dashed state", async () => {
  rows.current = [
    row({ id: "own", label: "Postgres", auto_start: true, state: "up", run_id: "r1" }),
    row({ id: "inh", label: "metrics", folder: ["prod"], bind_port: 9100, target_port: 9100 }),
    row({ id: "other", host_id: "h2" }),
  ];
  render(<HostTunnels hostId="h1" hostLabel="db-1" />);
  const items = await screen.findAllByRole("listitem");
  expect(items).toHaveLength(2);
  const [own, inh] = items as [HTMLElement, HTMLElement];
  expect(within(own).getByText("Auto with db-1")).toBeInTheDocument();
  expect(within(own).getByRole("button", { name: "Stop Postgres" })).toHaveTextContent("Stop");
  // A-08 status cell: the dot's shape plus visible text.
  const st = within(inh).getByText("Stopped, inherited");
  expect(st.querySelector(".tun-dot")).toHaveAttribute("data-dot", "inherited");
  expect(within(inh).getByText("Inherited from folder prod/ · metrics")).toBeInTheDocument();
  expect(within(inh).getByText("localhost:9100 → 127.0.0.1:9100")).toBeInTheDocument();
  expect(within(inh).queryByRole("button", { name: /Delete/ })).toBeNull();
});

it("adds a local tunnel, then starts it", async () => {
  rows.current = [];
  render(<HostTunnels hostId="h1" hostLabel="db-1" />);
  await userEvent.click(await screen.findByRole("button", { name: "Add tunnel" }));
  expect(screen.getByRole("radio", { name: "Local — reach a remote port here" })).toHaveAttribute(
    "aria-checked",
    "true",
  );
  await userEvent.type(screen.getByLabelText("Local port"), "16379");
  await userEvent.type(screen.getByLabelText("Target host (as seen from db-1)"), "127.0.0.1");
  await userEvent.type(screen.getByLabelText("Target port"), "6379");
  await userEvent.click(screen.getByLabelText("Start when db-1 connects"));
  rows.current = [row({ id: "new1", bind_port: 16379, target_port: 6379 })];
  await userEvent.click(screen.getByRole("button", { name: "Save and start" }));
  expect(commands.saveTunnel).toHaveBeenCalledWith({
    id: null,
    label: "Local 16379",
    kind: "local",
    bind_addr: "127.0.0.1",
    bind_port: 16379,
    target_host: "127.0.0.1",
    target_port: 6379,
    auto_start: true,
    host_id: "h1",
    folder: null,
  });
  expect(commands.startTunnel).toHaveBeenCalledWith("new1", "h1", false, expect.anything());
});

it("a running tunnel's note shows its uptime", async () => {
  const since = Math.floor(Date.now() / 1000) - (2 * 3600 + 14 * 60 + 5);
  rows.current = [row({ id: "u", label: "Postgres", state: "up", run_id: "r", up_since: since, down: 38e6 })];
  render(<HostTunnels hostId="h1" hostLabel="db-1" />);
  expect(await screen.findByText("Postgres · up 2h 14m · 38 MB")).toBeInTheDocument();
});

it("the form refuses a bad port with a sentence, not a parse error", async () => {
  commands.saveTunnel.mockClear();
  rows.current = [];
  render(<HostTunnels hostId="h1" hostLabel="db-1" />);
  await userEvent.click(await screen.findByRole("button", { name: "Add tunnel" }));
  await userEvent.type(screen.getByLabelText("Local port"), "70000");
  await userEvent.type(screen.getByLabelText("Target host (as seen from db-1)"), "127.0.0.1");
  await userEvent.type(screen.getByLabelText("Target port"), "6379");
  await userEvent.click(screen.getByRole("button", { name: "Save and start" }));
  expect(screen.getByRole("alert")).toHaveTextContent("The listen port must be a whole number from 0 to 65535");
  expect(commands.saveTunnel).not.toHaveBeenCalled();
  await userEvent.clear(screen.getByLabelText("Local port"));
  await userEvent.type(screen.getByLabelText("Local port"), "1.5");
  await userEvent.click(screen.getByRole("button", { name: "Save and start" }));
  expect(commands.saveTunnel).not.toHaveBeenCalled();
});

it("delete asks first, says a running tunnel stops, and shows a remote error escaped (ui-b M2, I3)", async () => {
  rows.current = [row({ id: "own", label: "Postgres", state: "up", run_id: "r1", error: "bad\u001b[31m‮x" })];
  render(<HostTunnels hostId="h1" hostLabel="db-1" />);
  expect(await screen.findByText("bad\\u202ex")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Delete tunnel Postgres" }));
  const dlg = await screen.findByRole("dialog");
  expect(dlg).toHaveTextContent("It is running and stops first.");
  expect(commands.deleteTunnel).not.toHaveBeenCalled();
  await userEvent.click(within(dlg).getByRole("button", { name: "Delete" }));
  expect(commands.deleteTunnel).toHaveBeenCalledWith("own");
});

it("a tunnel row's context menu has its buttons' actions; an inherited row has no Delete (A-09)", async () => {
  rows.current = [
    row({ id: "own", label: "Postgres", state: "up", run_id: "r1" }),
    row({ id: "inh", label: "metrics", folder: ["prod"] }),
  ];
  render(<HostTunnels hostId="h1" hostLabel="db-1" />);
  await screen.findByText("Stopped, inherited");
  const item = (name: string) =>
    screen.getByText(name, { exact: false, selector: ".tun-note" }).closest("[role=listitem]");
  const own = item("Postgres") ?? document.body;
  const names = () =>
    within(screen.getByRole("menu"))
      .getAllByRole("menuitem")
      .map((i) => i.textContent);
  fireEvent.contextMenu(own);
  await screen.findByRole("menu", { name: "Actions for tunnel Postgres" });
  expect(names()).toEqual(["Stop", "Delete…"]);
  await userEvent.click(screen.getByRole("menuitem", { name: "Delete…" }));
  expect(await screen.findByRole("dialog", { name: "Delete tunnel Postgres?" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  fireEvent.contextMenu(item("metrics") ?? document.body);
  await screen.findByRole("menu", { name: "Actions for tunnel metrics" });
  expect(names()).toEqual(["Start"]);
});
