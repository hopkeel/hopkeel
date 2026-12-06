import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { GuacServer } from "../../bindings";

const cmd = vi.hoisted(() => ({
  guacSetServerOptions: vi.fn(async () => null),
  guacSignIn: vi.fn(),
  guacSignOut: vi.fn(async () => null),
  guacCancelSignIn: vi.fn(async () => null),
  guacRemoveServer: vi.fn(async () => null),
  guacAddServer: vi.fn(),
  guacSignInMethod: vi.fn(),
  guacConnections: vi.fn(async () => []),
}));
vi.mock("../../bindings", () => ({ commands: cmd, GUAC_EVENT: "guac" }));
import { useUi } from "../../state/ui";
import { onShowServerInHosts } from "../hosts/reveal";
import { RemoteDesktop } from "./RemoteDesktop";
import { AddServer } from "./AddServer";
import { useRemote } from "./store";

const server = (p: Partial<GuacServer> = {}): GuacServer => ({
  id: "srv",
  name: "Work desktops",
  url: "https://desktops.example/",
  stay_signed_in: false,
  can_stay_signed_in: true,
  clipboard: "Off",
  state: { kind: "SignedOut" },
  ...p,
});
const SSO = { kind: "SingleSignOn", idp_host: "login.microsoftonline.com" } as const;
const setup = (servers: GuacServer[], methods = {}) => {
  useRemote.setState({ servers, loaded: true, error: null, conns: {}, methods, signInError: {} });
  return render(<RemoteDesktop />);
};
const row = (name: string) => screen.getByRole("group", { name });

beforeEach(() => {
  vi.clearAllMocks();
  useUi.setState({ editor: null });
});

it("lists each server with its address and who is signed in, under a Beta page", () => {
  setup([
    server(),
    server({ id: "b", name: "Lab", url: "https://lab.example/", state: { kind: "SignedIn", username: "ben" } }),
  ]);
  expect(screen.getByRole("heading", { name: /Remote desktop/ })).toBeInTheDocument();
  expect(screen.getAllByText("Beta").length).toBeGreaterThan(0);
  expect(within(row("Work desktops")).getByText("https://desktops.example/")).toBeInTheDocument();
  expect(within(row("Work desktops")).getByText("Signed out")).toBeInTheDocument();
  expect(within(row("Lab")).getByText("Signed in as ben")).toBeInTheDocument();
});

it("says how each server signs in", () => {
  setup([server(), server({ id: "p", name: "Pw" }), server({ id: "o", name: "Okta" })], {
    srv: SSO,
    p: { kind: "Password" },
    o: { kind: "SingleSignOn", idp_host: "acme.okta.com" },
  });
  expect(within(row("Work desktops")).getByText("Signs in with Microsoft")).toBeInTheDocument();
  expect(within(row("Pw")).getByText("Username and password")).toBeInTheDocument();
  expect(within(row("Okta")).getByText("Signs in at acme.okta.com")).toBeInTheDocument();
});

it("both options start off and save one option each", async () => {
  setup([server()], { srv: SSO });
  const stay = screen.getByRole("switch", { name: "Stay signed in to login.microsoftonline.com" });
  const clip = screen.getByRole("radiogroup", { name: "Share the clipboard" });
  expect(stay).toHaveAttribute("aria-checked", "false");
  expect(within(clip).getByRole("radio", { name: "Off" })).toHaveAttribute("aria-checked", "true");
  expect(screen.getByText(/keeps the identity provider's sign-in between app restarts/i)).toBeInTheDocument();
  await userEvent.click(stay);
  expect(cmd.guacSetServerOptions).toHaveBeenCalledWith("srv", true, null);
  expect(stay).toHaveAttribute("aria-checked", "true");
  await userEvent.click(within(clip).getByRole("radio", { name: "To this computer" }));
  expect(cmd.guacSetServerOptions).toHaveBeenCalledWith("srv", null, "ToThisComputer");
  expect(within(clip).getByRole("radio", { name: "To this computer" })).toHaveAttribute("aria-checked", "true");
  expect(screen.getByText(/Nothing goes from here to the remote/)).toBeInTheDocument();
  // Arrow keys move the choice, as in any radio group.
  await userEvent.keyboard("{ArrowRight}");
  expect(cmd.guacSetServerOptions).toHaveBeenLastCalledWith("srv", null, "ToRemote");
  expect(within(clip).getByRole("radio", { name: "To the remote" })).toHaveFocus();
});

// G7 review M4: saving never disables the focused option, so arrow keys keep moving.
it("ArrowRight twice moves twice while the first choice is still saving", async () => {
  setup([server()], { srv: SSO });
  let done = () => {};
  cmd.guacSetServerOptions.mockImplementationOnce(() => new Promise<null>((r) => (done = () => r(null))));
  const clip = screen.getByRole("radiogroup", { name: "Share the clipboard" });
  within(clip).getByRole("radio", { name: "Off" }).focus();
  await userEvent.keyboard("{ArrowRight}{ArrowRight}");
  expect(within(clip).getByRole("radio", { name: "To the remote" })).toHaveFocus();
  expect(within(clip).getByRole("radio", { name: "To the remote" })).toHaveAttribute("aria-checked", "true");
  await act(async () => done());
  expect(cmd.guacSetServerOptions).toHaveBeenLastCalledWith("srv", null, "ToRemote");
});

it("a password server has no identity provider to stay signed in to", () => {
  setup([server()], { srv: { kind: "Password" } });
  expect(screen.queryByRole("switch", { name: /Stay signed in/ })).toBeNull();
});

it("single sign-on waits on its window, and Cancel closes it", async () => {
  setup([server({ state: { kind: "SigningIn" } })], { srv: SSO });
  expect(screen.getByRole("status")).toHaveTextContent("Finish signing in in the window that opened");
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(cmd.guacCancelSignIn).toHaveBeenCalledWith("srv");
});

it("the window words don't depend on the probe: a failed probe still says where to finish (review M6)", () => {
  setup([server({ state: { kind: "SigningIn" } })], { srv: { kind: "Unknown", error: "Couldn't reach it" } });
  expect(screen.getByRole("status")).toHaveTextContent("Finish signing in in the window that opened");
});

it("Sign in and Sign out act on that server; a sign-in error reads in plain words", async () => {
  cmd.guacSignIn.mockRejectedValue({ kind: "AuthFailed", message: "The server refused the sign-in", details: null });
  setup([server()], { srv: SSO });
  await userEvent.click(screen.getByRole("button", { name: "Sign in to Work desktops" }));
  expect(cmd.guacSignIn).toHaveBeenCalledWith("srv", []);
  expect(await screen.findByRole("alert")).toHaveTextContent("The server refused the sign-in");
  act(() => useRemote.setState({ servers: [server({ state: { kind: "SignedIn", username: "ben" } })] }));
  await userEvent.click(screen.getByRole("button", { name: "Sign out of Work desktops" }));
  expect(cmd.guacSignOut).toHaveBeenCalledWith("srv");
});

it("Remove asks first, then forgets the server", async () => {
  setup([server()]);
  await userEvent.click(screen.getByRole("button", { name: "Remove Work desktops…" }));
  const dlg = await screen.findByRole("dialog");
  await userEvent.click(within(dlg).getByRole("button", { name: "Remove" }));
  expect(cmd.guacRemoveServer).toHaveBeenCalledWith("srv");
  expect(useRemote.getState().servers).toEqual([]);
});

it("Add server opens its form: the address, then the password server's sign-in in the same card", async () => {
  const page = setup([]);
  expect(screen.getByText(/No servers yet/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Add server" }));
  expect(useUi.getState().editor).toEqual({ kind: "guac-add" });
  page.unmount();
  cmd.guacAddServer.mockResolvedValue(server({ id: "n", name: "new.example", url: "https://new.example/" }));
  cmd.guacSignInMethod.mockResolvedValue({ kind: "Password" });
  cmd.guacSignIn.mockResolvedValueOnce({
    kind: "Needs",
    fields: [
      { name: "username", kind: { kind: "Username" } },
      { name: "password", kind: { kind: "Password" } },
    ],
  });
  const done = vi.fn();
  render(<AddServer onClose={done} />);
  expect(screen.getByRole("dialog", { name: "Add a Guacamole server" })).toHaveTextContent("Step 1");
  await userEvent.type(screen.getByLabelText("Server address"), "https://new.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  // Named after its host; asked how it signs in, then for its fields.
  expect(cmd.guacAddServer).toHaveBeenCalledWith("new.example", "https://new.example/");
  expect(cmd.guacSignInMethod).toHaveBeenCalledWith("n");
  expect(await screen.findByText("Certificate verified for new.example")).toBeInTheDocument();
  expect(cmd.guacSignIn).toHaveBeenCalledWith("n", []);
  // R1: nothing offers to save the password.
  expect(screen.queryByRole("checkbox")).toBeNull();
  cmd.guacSignIn.mockResolvedValueOnce({ kind: "SignedIn", username: "ben" });
  await userEvent.type(screen.getByLabelText("Username"), "ben");
  await userEvent.type(screen.getByLabelText("Password"), "pw");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(done).toHaveBeenCalled();
});

it("a single sign-on server says where it signs in, and its button opens the window", async () => {
  cmd.guacAddServer.mockResolvedValue(server({ id: "n", name: "desk.example", url: "https://desk.example/" }));
  cmd.guacSignInMethod.mockResolvedValue(SSO);
  cmd.guacSignIn.mockResolvedValue({ kind: "SignedIn", username: "ana" });
  const done = vi.fn();
  render(<AddServer onClose={done} />);
  await userEvent.type(screen.getByLabelText("Server address"), "https://desk.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(await screen.findByText(/desk\.example signs in with Microsoft\./)).toBeInTheDocument();
  // No window until asked.
  expect(cmd.guacSignIn).not.toHaveBeenCalled();
  const shown = vi.fn();
  const off = onShowServerInHosts(shown);
  await userEvent.click(screen.getByRole("button", { name: "Sign in with Microsoft" }));
  off();
  expect(cmd.guacSignIn).toHaveBeenCalledWith("n", []);
  expect(done).toHaveBeenCalled();
  // Hosts selects the new server, whose folder says to finish in the window.
  expect(shown).toHaveBeenCalledWith("n");
});

it("a refused address keeps the form and says why", async () => {
  cmd.guacAddServer.mockRejectedValue({ kind: "Invalid", message: "Use an https address", details: null });
  render(<AddServer onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Server address"), "http://x.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Use an https address");
  expect(screen.getByLabelText("Server address")).toHaveValue("http://x.example/");
});

it("a server that can't be reached says so and is taken out again, so a retry adds it once", async () => {
  cmd.guacAddServer.mockResolvedValue(server({ id: "n", url: "https://down.example/" }));
  cmd.guacSignInMethod.mockRejectedValueOnce({ kind: "Network", message: "No route to host", details: null });
  useRemote.setState({ servers: [], methods: {} });
  render(<AddServer onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Server address"), "https://down.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Couldn't reach down.example. No route to host");
  expect(cmd.guacRemoveServer).toHaveBeenCalledWith("n");
  expect(useRemote.getState().servers).toEqual([]);
  cmd.guacSignInMethod.mockResolvedValueOnce(SSO);
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(await screen.findByRole("button", { name: "Sign in with Microsoft" })).toBeInTheDocument();
  expect(useRemote.getState().servers).toHaveLength(1);
});

it("where this device can't keep a sign-in apart (macOS before 14), Stay signed in isn't offered", () => {
  setup([server({ can_stay_signed_in: false })], { srv: SSO });
  expect(screen.queryByRole("switch", { name: /Stay signed in/ })).toBeNull();
  expect(screen.getByRole("radiogroup", { name: "Share the clipboard" })).toBeInTheDocument();
});
