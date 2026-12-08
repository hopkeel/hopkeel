import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));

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
import { TunnelForm } from "./TunnelForm";
import { useTunnels } from "./store";
import { useHosts } from "../../state/hosts";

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

const addTunnel = async () => {
  rows.current = [];
  render(<HostTunnels hostId="h1" hostLabel="db-1" />);
  await userEvent.click(await screen.findByRole("button", { name: "Add tunnel" }));
};
const field = (name: string) => screen.getByRole("textbox", { name });
const retype = async (name: string, text: string) => {
  await userEvent.clear(field(name));
  await userEvent.type(field(name), text);
};

it("adds a local tunnel from two host:port fields, then starts it", async () => {
  useHosts.setState({ vault: { id: "v", name: "personal" } });
  await addTunnel();
  expect(screen.getByRole("radio", { name: "Local — reach a remote port here" })).toHaveAttribute(
    "aria-checked",
    "true",
  );
  expect(field("Listen on · this computer")).toHaveValue("127.0.0.1:8080");
  expect(field("Listen on · this computer")).toHaveAttribute("placeholder", "host:port");
  await userEvent.type(field("Forward to · as seen from db-1"), "127.0.0.1:6379");
  // Untouched, the listen port follows the target: 1 + its port.
  expect(field("Listen on · this computer")).toHaveValue("127.0.0.1:16379");
  expect(screen.getByText("Only this computer can connect")).toBeInTheDocument();
  await userEvent.click(screen.getByLabelText("Start when db-1 connects"));
  rows.current = [row({ id: "new1", bind_port: 16379, target_port: 6379 })];
  await userEvent.click(screen.getByRole("button", { name: "Save and start" }));
  expect(commands.saveTunnel).toHaveBeenCalledWith({
    id: null,
    vault_id: "v",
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
  expect(toastTexts()).toContain("Saved Local 16379");
});

it("remote: labelled by direction, IPv6 in brackets saved without them", async () => {
  commands.saveTunnel.mockClear();
  await addTunnel();
  await userEvent.click(screen.getByRole("radio", { name: "Remote — expose a local port there" }));
  await retype("Listen on · db-1", "[[::1]:8080");
  await userEvent.type(field("Forward to · as seen from this computer"), "[[::1]:3000");
  expect(screen.getByText("Only db-1 can connect")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Save and start" }));
  expect(commands.saveTunnel).toHaveBeenCalledWith(
    expect.objectContaining({
      kind: "remote",
      bind_addr: "::1",
      bind_port: 8080,
      target_host: "::1",
      target_port: 3000,
    }),
  );
});

it("SOCKS shows only Listen on; port 0 is a hint, not an error", async () => {
  await addTunnel();
  await userEvent.click(screen.getByRole("radio", { name: "SOCKS proxy" }));
  expect(field("Listen on · this computer")).toHaveValue("127.0.0.1:1080");
  expect(screen.queryByRole("textbox", { name: /Forward to/ })).toBeNull();
  await retype("Listen on · this computer", "127.0.0.1:0");
  expect(field("Listen on · this computer")).toHaveAccessibleDescription("Port 0 picks a free port");
});

it("a listener on another address says who can connect and goes through the confirmation", async () => {
  await addTunnel();
  await userEvent.click(screen.getByRole("radio", { name: "SOCKS proxy" }));
  await retype("Listen on · this computer", "0.0.0.0:1080");
  expect(screen.getByText("Anyone who can reach this computer can connect")).toBeInTheDocument();
  commands.startTunnel.mockClear();
  rows.current = [row({ id: "new1", kind: "dynamic", bind_addr: "0.0.0.0", bind_port: 1080 })];
  await userEvent.click(screen.getByRole("button", { name: "Save and start" }));
  expect(commands.startTunnel).not.toHaveBeenCalled();
  expect(useTunnels.getState().confirm).toMatchObject({ id: "new1", bind_addr: "0.0.0.0" });
  useTunnels.setState({ confirm: null });
});

it("a running tunnel's note shows its uptime", async () => {
  const since = Math.floor(Date.now() / 1000) - (2 * 3600 + 14 * 60 + 5);
  rows.current = [row({ id: "u", label: "Postgres", state: "up", run_id: "r", up_since: since, down: 38e6 })];
  render(<HostTunnels hostId="h1" hostLabel="db-1" />);
  expect(await screen.findByText("Postgres · up 2h 14m · 38 MB")).toBeInTheDocument();
});

it("the fields refuse a missing host or a bad port inline, and nothing is saved", async () => {
  commands.saveTunnel.mockClear();
  await addTunnel();
  await userEvent.type(field("Forward to · as seen from db-1"), "db.internal:70000");
  await userEvent.click(screen.getByRole("button", { name: "Save and start" }));
  const fwd = field("Forward to · as seen from db-1");
  expect(fwd).toHaveAttribute("aria-invalid", "true");
  expect(fwd).toHaveAccessibleDescription("Port must be 1–65535");
  await retype("Listen on · this computer", ":15432");
  expect(field("Listen on · this computer")).toHaveAccessibleDescription("Enter a host");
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
  expect(toastTexts()).toContain("Deleted Postgres");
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

it("the_tunnel_type_radios_take_the_arrow_keys_home_and_end", async () => {
  render(<TunnelForm hostId="h1" hostLabel="db" onDone={() => {}} />);
  const type = screen.getByRole("radiogroup", { name: "Type" });
  const local = within(type).getByRole("radio", { name: /^Local/ });
  expect(
    within(type)
      .getAllByRole("radio")
      .map((r) => r.tabIndex),
  ).toEqual([0, -1, -1]);
  local.focus();
  await userEvent.keyboard("{ArrowRight}");
  expect(within(type).getByRole("radio", { name: /^Remote/ })).toBeChecked();
  expect(within(type).getByRole("radio", { name: /^Remote/ })).toHaveFocus();
  await userEvent.keyboard("{End}");
  expect(within(type).getByRole("radio", { name: "SOCKS proxy" })).toBeChecked();
  await userEvent.keyboard("{ArrowRight}");
  expect(local).toBeChecked();
  await userEvent.keyboard("{Home}");
  expect(local).toHaveFocus();
});

it("Save and start says Saving… (disabled) while the tunnel saves", async () => {
  let done: () => void = () => {};
  commands.saveTunnel.mockImplementationOnce(() => new Promise((r) => (done = () => r("new1"))));
  useHosts.setState({ vault: { id: "v", name: "personal" } });
  await addTunnel();
  await userEvent.type(field("Forward to · as seen from db-1"), "127.0.0.1:6379");
  await userEvent.click(screen.getByRole("button", { name: "Save and start" }));
  expect(screen.getByRole("button", { name: "Saving…" })).toBeDisabled();
  done();
  await vi.waitFor(() => expect(toastTexts()).toEqual(["Saved Local 16379"]));
});

it("a second Save and start while the tunnel starts saves nothing more", async () => {
  commands.saveTunnel.mockClear();
  let started: () => void = () => {};
  commands.startTunnel.mockImplementationOnce(() => new Promise((r) => (started = () => r("run1"))));
  useHosts.setState({ vault: { id: "v", name: "personal" } });
  await addTunnel();
  await userEvent.type(field("Forward to · as seen from db-1"), "127.0.0.1:6379");
  rows.current = [row({ id: "new1", bind_port: 16379, target_port: 6379 })];
  await userEvent.click(screen.getByRole("button", { name: "Save and start" }));
  await vi.waitFor(() => expect(commands.startTunnel).toHaveBeenCalled());
  // Saved, still starting: the button is off, and a click that gets through anyway does nothing.
  const again = screen.getByRole("button", { name: "Save and start" });
  expect(again).toBeDisabled();
  again.removeAttribute("disabled");
  fireEvent.click(again);
  started();
  await vi.waitFor(() => expect(toastTexts()).toEqual(["Saved Local 16379"]));
  expect(commands.saveTunnel).toHaveBeenCalledTimes(1);
});
