import { act, render, renderHook, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { GuacConnection, GuacServer } from "../../bindings";

const cmd = vi.hoisted(() => ({
  guacSignIn: vi.fn(),
  guacSignOut: vi.fn(),
  guacCancelSignIn: vi.fn(async () => null),
  guacConnections: vi.fn(async () => []),
}));
vi.mock("../../bindings", () => ({ commands: cmd, GUAC_EVENT: "guac" }));
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { openAction, RemoteFolder, useRemotePick } from "./RemoteFolder";
import { RemoteTree } from "./RemoteTree";
import { useRemote } from "./store";

const conn = (
  id: string,
  name: string,
  protocol: string,
  groups: string[] = [],
  more: Partial<GuacConnection> = {},
): GuacConnection => ({
  id,
  data_source: "postgresql",
  name,
  protocol,
  groups,
  active: 0,
  shared_views: [],
  pool: null,
  ...more,
});
const LIST = [
  conn("1", "Office RDP", "rdp"),
  conn("2", "Build box", "ssh", ["Lab"]),
  conn("3", "Kiosk", "vnc", ["Lab", "Floor 2"]),
];
const server = (state: GuacServer["state"]): GuacServer => ({
  id: "srv",
  name: "Work desktops",
  url: "https://desktops.example/",
  stay_signed_in: false,
  can_stay_signed_in: true,
  clipboard: "Off",
  state,
});
const IN = server({ kind: "SignedIn", username: "ben" });
const put = (s: GuacServer, conns = {}) =>
  useRemote.setState({ servers: [s], loaded: true, error: null, conns, methods: {}, signInError: {} });
const loaded = { srv: { status: "loaded", list: LIST } } as const;

beforeEach(() => {
  vi.clearAllMocks();
  useSessions.setState({ sessions: {} });
});

it("signed out: the folder asks to sign in, with one button", async () => {
  cmd.guacSignIn.mockResolvedValue({ kind: "SignedIn", username: "ben" });
  put(server({ kind: "SignedOut" }));
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  expect(screen.getByText("Sign in to see connections")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Sign in" }));
  expect(cmd.guacSignIn).toHaveBeenCalledWith("srv", []);
});

it("an expired sign-in offers one click to sign in again", async () => {
  cmd.guacSignIn.mockResolvedValue({ kind: "SignedIn", username: "ben" });
  put(server({ kind: "SignInNeeded" }));
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  await userEvent.click(screen.getByRole("button", { name: "Sign in again to Work desktops" }));
  expect(cmd.guacSignIn).toHaveBeenCalledWith("srv", []);
});

it("single sign-on in progress waits on its window, with Cancel", async () => {
  put(server({ kind: "SigningIn" }));
  useRemote.setState({ methods: { srv: { kind: "SingleSignOn", idp_host: "login.microsoftonline.com" } } });
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  expect(screen.getByRole("status")).toHaveTextContent("Finish signing in in the window that opened");
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(cmd.guacCancelSignIn).toHaveBeenCalledWith("srv");
});

it("the window words don't depend on the probe (review M6)", () => {
  put(server({ kind: "SigningIn" }));
  useRemote.setState({ methods: { srv: { kind: "Unknown", error: "Couldn't reach it" } } });
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  expect(screen.getByRole("status")).toHaveTextContent("Finish signing in in the window that opened");
});

it("lists a group's connections with their protocol, and its groups to open", async () => {
  put(IN, loaded);
  const go = vi.fn();
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={go} />);
  const grid = screen.getByRole("grid", { name: "Connections" });
  const office = within(grid).getByRole("row", { name: /Office RDP/ });
  expect(within(office).getByText("RDP")).toBeInTheDocument();
  // Only what is directly here, after its groups.
  expect(within(grid).queryByRole("row", { name: /Build box/ })).toBeNull();
  await userEvent.dblClick(within(grid).getByRole("row", { name: /Lab/ }));
  expect(go).toHaveBeenCalledWith({ kind: "remote", server: "srv", path: ["Lab"] });
});

it("double-click or Enter opens a connection in a new tab", async () => {
  put(IN, loaded);
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: ["Lab"] }} onSelect={() => {}} />);
  await userEvent.dblClick(screen.getByRole("row", { name: /Build box/ }));
  const [s] = Object.values(useSessions.getState().sessions);
  expect(s?.title).toBe("Build box");
  expect(s?.target.remote).toEqual({
    serverId: "srv",
    serverName: "Work desktops",
    dataSource: "postgresql",
    connectionId: "2",
    protocol: "ssh",
  });
  act(() => screen.getByRole("row", { name: /Build box/ }).focus());
  await userEvent.keyboard("{Enter}");
  expect(Object.keys(useSessions.getState().sessions)).toHaveLength(2);
});

it("a filter finds connections by name anywhere below", async () => {
  put(IN, loaded);
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  await userEvent.type(screen.getByRole("searchbox", { name: "Filter connections" }), "kio");
  expect(screen.getByRole("row", { name: /Kiosk/ })).toBeInTheDocument();
  expect(screen.queryByRole("row", { name: /Office RDP/ })).toBeNull();
});

it("a load error reads in plain words, with Try again", async () => {
  put(IN, { srv: { status: "error", message: "The server couldn't be reached." } });
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  expect(screen.getByRole("alert")).toHaveTextContent("The server couldn't be reached.");
  await userEvent.click(screen.getByRole("button", { name: "Try again" }));
  expect(cmd.guacConnections).toHaveBeenCalledWith("srv");
});

it("the tree shows each server below the vaults, marked Beta, with its groups", async () => {
  put(IN, loaded);
  const go = vi.fn();
  render(
    <ul role="tree" aria-label="t">
      <RemoteTree sel={{ kind: "recent" }} tabStop="recent" onSelect={go} />
    </ul>,
  );
  const top = screen.getByRole("treeitem", { name: /Work desktops/ });
  expect(within(top).getByText("Beta")).toBeInTheDocument();
  expect(screen.getByRole("treeitem", { name: "Lab" })).toBeInTheDocument();
  expect(screen.getByRole("treeitem", { name: "Floor 2" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("treeitem", { name: "Floor 2" }));
  expect(go).toHaveBeenCalledWith({ kind: "remote", server: "srv", path: ["Lab", "Floor 2"] });
});

it("the tree ends with Add Guacamole server…, which opens the add flow", async () => {
  put(IN, loaded);
  render(
    <ul role="tree" aria-label="t">
      <RemoteTree sel={{ kind: "recent" }} tabStop="recent" onSelect={() => {}} />
    </ul>,
  );
  await userEvent.click(screen.getByRole("button", { name: "Add Guacamole server…" }));
  expect(useUi.getState().editor).toEqual({ kind: "guac-add" });
});

it("signed in: says who, with Sign out and Refresh", async () => {
  put(IN, loaded);
  cmd.guacSignOut.mockResolvedValue(null);
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  expect(screen.getByText("Signed in as ben")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Refresh connections" }));
  expect(cmd.guacConnections).toHaveBeenCalledWith("srv");
  await userEvent.click(screen.getByRole("button", { name: "Sign out" }));
  expect(cmd.guacSignOut).toHaveBeenCalledWith("srv");
});

it("a pool and a shared view are listed with their type and login, and neither opens", async () => {
  const office = conn("1", "Office RDP", "rdp", [], { shared_views: ["Watch only"] });
  const pool = conn("9", "Training PCs", "rdp", [], { pool: 4, active: 3 });
  put(IN, { srv: { status: "loaded", list: [office, pool, conn("4", "Jump", "ssh")] } });
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  const grid = screen.getByRole("grid", { name: "Connections" });
  expect(
    within(grid)
      .getAllByRole("columnheader")
      .map((h) => h.textContent),
  ).toEqual(["Name", "Type", "Login"]);
  const rows = within(grid).getAllByRole("row").slice(1);
  // The shared view sits under its connection.
  expect(rows.map((r) => r.querySelector(".rf-label")?.textContent)).toEqual([
    "Jump",
    "Office RDP",
    "Watch only",
    "Training PCs",
  ]);
  const [ssh, first, view, poolRow] = rows;
  if (!first || !view || !ssh || !poolRow) throw new Error("four rows");
  expect(within(first).getByText("Held by the server")).toBeInTheDocument();
  expect(within(view).getByText("View of Office RDP")).toBeInTheDocument();
  expect(within(ssh).getByRole("img", { name: "Terminal (SSH)" })).toBeInTheDocument();
  expect(within(poolRow).getByRole("img", { name: "Pool: opens any free machine" })).toBeInTheDocument();
  expect(within(poolRow).getByText("3 of 4 busy")).toBeInTheDocument();
  expect(poolRow).toHaveAttribute("aria-disabled", "true");
  await userEvent.dblClick(poolRow);
  await userEvent.dblClick(view);
  expect(useSessions.getState().sessions).toEqual({});
});

it("the details card follows the highlighted row from the first view, then the row in focus", () => {
  put(IN, { srv: { status: "loaded", list: [LIST[0] as GuacConnection] } });
  const { unmount } = render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  // No focus yet: the first row is highlighted, and it is the card's.
  expect(useRemote.getState().picked).toEqual({ server: "srv", c: LIST[0], view: null });
  unmount();
  put(IN, loaded);
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  // The first row is a group: no card.
  expect(useRemote.getState().picked).toBeNull();
  act(() => screen.getByRole("row", { name: /Office RDP/ }).focus());
  expect(useRemote.getState().picked).toEqual({ server: "srv", c: LIST[0], view: null });
});

it("a filter that matches nothing clears the pick, so the rail has no Open for a row not shown (review 3)", async () => {
  put(IN, { srv: { status: "loaded", list: [LIST[0] as GuacConnection] } });
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  expect(useRemote.getState().picked?.c).toEqual(LIST[0]);
  await userEvent.type(screen.getByRole("searchbox", { name: "Filter connections" }), "zzz");
  expect(screen.getByText("No connections match.")).toBeInTheDocument();
  expect(useRemote.getState().picked).toBeNull();
  await userEvent.clear(screen.getByRole("searchbox", { name: "Filter connections" }));
  expect(useRemote.getState().picked?.c).toEqual(LIST[0]);
});

it("useRemotePick gives the rail the latest copy of the pick, and none outside its server", () => {
  put(IN, { srv: { status: "loaded", list: [LIST[0] as GuacConnection] } });
  useRemote.setState({ picked: { server: "srv", c: LIST[0] as GuacConnection, view: null } });
  const at = { kind: "remote", server: "srv", path: [] } as const;
  const { result, rerender } = renderHook(({ sel }) => useRemotePick(sel), { initialProps: { sel: at as never } });
  expect(result.current).toEqual({ server: IN, c: LIST[0], view: null });
  // A Refresh changes the count: the rail shows the new one.
  const fresher = { ...(LIST[0] as GuacConnection), active: 2 };
  act(() => useRemote.setState({ conns: { srv: { status: "loaded", list: [fresher] } } }));
  expect(result.current?.c.active).toBe(2);
  // Gone from the list, or another folder of Hosts: nothing.
  act(() => useRemote.setState({ conns: { srv: { status: "loaded", list: [] } } }));
  expect(result.current).toBeNull();
  rerender({ sel: { kind: "folder", path: [] } as never });
  expect(result.current).toBeNull();
});

it("openAction: Open for a connection; disabled, saying why, for a pool or a shared view", () => {
  expect(openAction(null)).toBeNull();
  const c = LIST[0] as GuacConnection;
  expect(openAction({ server: IN, c, view: null })).toMatchObject({ label: "Open", why: null });
  expect(openAction({ server: IN, c, view: "Watch only" })?.why).toBe("Hopkeel can't open a shared view yet.");
  expect(openAction({ server: IN, c: { ...c, pool: 0 }, view: null })?.why).toBe("Hopkeel can't open a pool yet.");
});

it("a pool or a shared view is picked too, so the rail can say why it doesn't open", () => {
  const office = conn("1", "Office RDP", "rdp", [], { shared_views: ["Watch only"] });
  const pool = conn("9", "Training PCs", "rdp", [], { pool: 4 });
  put(IN, { srv: { status: "loaded", list: [office, pool] } });
  render(<RemoteFolder sel={{ kind: "remote", server: "srv", path: [] }} onSelect={() => {}} />);
  act(() => screen.getByRole("row", { name: /Watch only/ }).focus());
  expect(useRemote.getState().picked).toEqual({ server: "srv", c: office, view: "Watch only" });
  act(() => screen.getByRole("row", { name: /Training PCs/ }).focus());
  expect(useRemote.getState().picked).toEqual({ server: "srv", c: pool, view: null });
});
