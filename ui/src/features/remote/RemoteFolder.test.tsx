import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { GuacConnection, GuacServer } from "../../bindings";

const cmd = vi.hoisted(() => ({
  guacSignIn: vi.fn(),
  guacCancelSignIn: vi.fn(async () => null),
  guacConnections: vi.fn(async () => []),
}));
vi.mock("../../bindings", () => ({ commands: cmd, GUAC_EVENT: "guac" }));
import { useSessions } from "../../state/sessions";
import { RemoteFolder } from "./RemoteFolder";
import { RemoteTree } from "./RemoteTree";
import { useRemote } from "./store";

const conn = (id: string, name: string, protocol: string, groups: string[] = []): GuacConnection => ({
  id,
  data_source: "postgresql",
  name,
  protocol,
  groups,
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
  share_clipboard: false,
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
