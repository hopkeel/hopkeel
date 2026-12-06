import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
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
import { requestEditor, useUi } from "../../state/ui";
import { EditorFlyover } from "../hosts/EditorFlyover";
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
/** What guac_add_server answers for a server this call added. */
const fresh = (s: GuacServer) => ({ server: s, added: true });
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
  cmd.guacAddServer.mockResolvedValue(fresh(server({ id: "n", name: "new.example", url: "https://new.example/" })));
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
  expect(screen.getByRole("dialog", { name: "Add a Guacamole server" })).toHaveTextContent("Step 1 of 2");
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
  cmd.guacAddServer.mockResolvedValue(fresh(server({ id: "n", name: "desk.example", url: "https://desk.example/" })));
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
  cmd.guacAddServer.mockResolvedValue(fresh(server({ id: "n", url: "https://down.example/" })));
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

/** A promise and its resolve, for a request that hasn't answered yet. */
function later<T>() {
  let resolve: (v: T) => void = () => {};
  const p = new Promise<T>((r) => {
    resolve = r;
  });
  return { p, resolve };
}

it("a first sign-in round that fails keeps the server, and Continue tries it again without adding it twice (review I1)", async () => {
  cmd.guacAddServer.mockResolvedValue(fresh(server({ id: "n", url: "https://new.example/" })));
  cmd.guacSignInMethod.mockResolvedValue({ kind: "Password" });
  cmd.guacSignIn.mockRejectedValueOnce({ kind: "Network", message: "The server stopped answering", details: null });
  useRemote.setState({ servers: [], methods: {} });
  render(<AddServer onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Server address"), "https://new.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("The server stopped answering");
  expect(cmd.guacRemoveServer).not.toHaveBeenCalled();
  cmd.guacSignIn.mockResolvedValueOnce({ kind: "Needs", fields: [{ name: "username", kind: { kind: "Username" } }] });
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(await screen.findByLabelText("Username")).toBeInTheDocument();
  expect(cmd.guacAddServer).toHaveBeenCalledTimes(1);
  expect(cmd.guacSignInMethod).toHaveBeenCalledTimes(2);
  expect(useRemote.getState().servers).toHaveLength(1);
});

it("the same address as a listed server reuses it: the list doesn't grow, and Cancel leaves it there", async () => {
  const had = server({ id: "srv", url: "https://desktops.example/" });
  cmd.guacAddServer.mockResolvedValue({ server: had, added: false });
  const probe = later<unknown>();
  cmd.guacSignInMethod.mockReturnValueOnce(probe.p);
  useRemote.setState({ servers: [had], methods: {} });
  const done = vi.fn();
  render(<AddServer onClose={done} />);
  await userEvent.type(screen.getByLabelText("Server address"), "https://desktops.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(done).toHaveBeenCalled();
  await act(async () => probe.resolve({ kind: "Password" }));
  expect(cmd.guacRemoveServer).not.toHaveBeenCalled();
  expect(useRemote.getState().servers).toEqual([had]);
});

it("Cancel works while the server is slow; a server this attempt added goes again when it answers (review I2)", async () => {
  const add = later<{ server: GuacServer; added: boolean }>();
  cmd.guacAddServer.mockReturnValueOnce(add.p);
  cmd.guacSignInMethod.mockResolvedValue({ kind: "Password" });
  useRemote.setState({ servers: [], methods: {} });
  const done = vi.fn();
  render(<AddServer onClose={done} />);
  await userEvent.type(screen.getByLabelText("Server address"), "https://slow.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(screen.getByRole("status")).toHaveTextContent("Checking the server");
  expect(screen.getByRole("button", { name: "Cancel" })).toBeEnabled();
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(done).toHaveBeenCalledTimes(1);
  await act(async () => add.resolve(fresh(server({ id: "n", url: "https://slow.example/" }))));
  await waitFor(() => expect(cmd.guacRemoveServer).toHaveBeenCalledWith("n"));
  // The late answer goes nowhere: no second close, no sign-in round.
  expect(done).toHaveBeenCalledTimes(1);
  expect(cmd.guacSignIn).not.toHaveBeenCalled();
});

it("re-adding a listed address before the list has loaded, then cancelling, keeps the server (review R2-1)", async () => {
  const had = server({ id: "srv", url: "https://desktops.example/" });
  const add = later<{ server: GuacServer; added: boolean }>();
  cmd.guacAddServer.mockReturnValueOnce(add.p);
  cmd.guacSignInMethod.mockResolvedValue({ kind: "Password" });
  useRemote.setState({ servers: [], loaded: false, methods: {} });
  render(<AddServer onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Server address"), "https://desktops.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  // Rust says it was already listed: this attempt added nothing, so it takes nothing away.
  await act(async () => add.resolve({ server: had, added: false }));
  await act(async () => {});
  expect(cmd.guacRemoveServer).not.toHaveBeenCalled();
});

it("cancel, then add the same address again before the first add lands: the second attempt's server stays (review R2-2)", async () => {
  const first = later<{ server: GuacServer; added: boolean }>();
  const second = later<{ server: GuacServer; added: boolean }>();
  cmd.guacAddServer.mockReturnValueOnce(first.p).mockReturnValueOnce(second.p);
  cmd.guacSignInMethod.mockResolvedValue({ kind: "Password" });
  cmd.guacSignIn.mockResolvedValue({ kind: "Needs", fields: [{ name: "username", kind: { kind: "Username" } }] });
  useRemote.setState({ servers: [], methods: {} });
  const a = render(<AddServer onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Server address"), "https://new.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  a.unmount();
  render(<AddServer onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Server address"), "https://new.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  // The first add lands now and created the server; the second finds it listed.
  const s = server({ id: "n", url: "https://new.example/" });
  await act(async () => first.resolve({ server: s, added: true }));
  await act(async () => second.resolve({ server: s, added: false }));
  expect(await screen.findByLabelText("Username")).toBeInTheDocument();
  expect(cmd.guacRemoveServer).not.toHaveBeenCalled();
  expect(useRemote.getState().servers.map((x) => x.id)).toEqual(["n"]);
});

it("Esc closes the card while it is busy", async () => {
  cmd.guacAddServer.mockReturnValueOnce(later<never>().p);
  const done = vi.fn();
  render(<AddServer onClose={done} />);
  await userEvent.type(screen.getByLabelText("Server address"), "https://slow.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
  await waitFor(() => expect(done).toHaveBeenCalled());
});

it("an unreachable server that can't be taken out again says so (review 11)", async () => {
  cmd.guacAddServer.mockResolvedValue(fresh(server({ id: "n", url: "https://down.example/" })));
  cmd.guacSignInMethod.mockRejectedValueOnce({ kind: "Network", message: "No route to host", details: null });
  cmd.guacRemoveServer.mockRejectedValueOnce({ kind: "Io", message: "The disk is full", details: null });
  useRemote.setState({ servers: [], methods: {} });
  render(<AddServer onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Server address"), "https://down.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent("Couldn't reach down.example. No route to host");
  expect(alert).toHaveTextContent("It's still in the list: removing it failed. The disk is full");
});

/** The tree's "Add Guacamole server…" and the editor host it opens the card in, as the Hosts tab has them. */
function Opener() {
  return (
    <>
      <button type="button" onClick={() => requestEditor({ kind: "guac-add" })}>
        Add Guacamole server…
      </button>
      <EditorFlyover />
    </>
  );
}

it("focus goes to each step's first control, and back to Add Guacamole server… on close (review 5)", async () => {
  cmd.guacAddServer.mockResolvedValue(fresh(server({ id: "n", url: "https://desk.example/" })));
  cmd.guacSignInMethod.mockResolvedValue(SSO);
  render(<Opener />);
  const opener = screen.getByRole("button", { name: "Add Guacamole server…" });
  await userEvent.click(opener);
  await waitFor(() => expect(screen.getByLabelText("Server address")).toHaveFocus());
  await userEvent.type(screen.getByLabelText("Server address"), "https://desk.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  const sso = await screen.findByRole("button", { name: "Sign in with Microsoft" });
  await waitFor(() => expect(sso).toHaveFocus());
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() => expect(opener).toHaveFocus());
});

it("on the password path, focus goes to Username, then to the code, and back to the opener on close", async () => {
  cmd.guacAddServer.mockResolvedValue(fresh(server({ id: "n", url: "https://new.example/" })));
  cmd.guacSignInMethod.mockResolvedValue({ kind: "Password" });
  const USER_PASS = [
    { name: "username", kind: { kind: "Username" } },
    { name: "password", kind: { kind: "Password" } },
  ];
  cmd.guacSignIn
    .mockResolvedValueOnce({ kind: "Needs", fields: USER_PASS })
    .mockResolvedValueOnce({ kind: "Needs", fields: [...USER_PASS, { name: "code", kind: { kind: "Code" } }] });
  render(<Opener />);
  const opener = screen.getByRole("button", { name: "Add Guacamole server…" });
  await userEvent.click(opener);
  await userEvent.type(screen.getByLabelText("Server address"), "https://new.example/");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  await waitFor(() => expect(screen.getByLabelText("Username")).toHaveFocus());
  expect(screen.getByRole("dialog")).toHaveTextContent("Step 1 of 2");
  await userEvent.type(screen.getByLabelText("Username"), "ben");
  await userEvent.type(screen.getByLabelText("Password"), "pw");
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  const dlg = await screen.findByRole("dialog", { name: "Enter your one-time code" });
  expect(dlg).toHaveTextContent("Step 2 of 2");
  // Seen above the boxes, not only their name.
  expect(within(dlg).getByText("One-time code")).toBeVisible();
  expect(within(dlg).getByRole("button", { name: "Sign in" })).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() => expect(opener).toHaveFocus());
});

it("where this device can't keep a sign-in apart (macOS before 14), Stay signed in isn't offered", () => {
  setup([server({ can_stay_signed_in: false })], { srv: SSO });
  expect(screen.queryByRole("switch", { name: /Stay signed in/ })).toBeNull();
  expect(screen.getByRole("radiogroup", { name: "Share the clipboard" })).toBeInTheDocument();
});
