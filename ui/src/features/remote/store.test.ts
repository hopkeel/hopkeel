import { beforeEach, describe, expect, it, vi } from "vitest";
import type { GuacConnection, GuacServer } from "../../bindings";
import { useUi } from "../../state/ui";

const cmd = vi.hoisted(() => ({
  guacServers: vi.fn(),
  guacSignInMethod: vi.fn(),
  guacAddServer: vi.fn(),
  guacRemoveServer: vi.fn(),
  guacSetServerOptions: vi.fn(),
  guacSignIn: vi.fn(),
  guacSignOut: vi.fn(),
  guacCancelSignIn: vi.fn(),
  guacConnections: vi.fn(),
}));
vi.mock("../../bindings", () => ({ commands: cmd, GUAC_EVENT: "guac" }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

const { answerSignIn, loadConnections, loadServers, methodWords, onGuacEvent, signIn, useRemote } =
  await import("./store");

const SERVER: GuacServer = {
  id: "s1",
  name: "Work desktops",
  url: "https://desktops.example/",
  stay_signed_in: false,
  can_stay_signed_in: true,
  share_clipboard: false,
  state: { kind: "SignedOut" },
};
const CONN: GuacConnection = {
  id: "1",
  data_source: "postgresql",
  name: "Office RDP",
  protocol: "rdp",
  groups: [],
  active: 0,
  shared_views: [],
  pool: false,
};
const flush = () => new Promise((r) => setTimeout(r, 0));

beforeEach(() => {
  vi.clearAllMocks();
  useRemote.setState({ servers: [SERVER], loaded: true, error: null, conns: {}, methods: {}, signInError: {} });
  useUi.setState({ editor: null });
  cmd.guacSignInMethod.mockResolvedValue({ kind: "Password" });
  cmd.guacConnections.mockResolvedValue([CONN]);
});

describe("signing in to a server", () => {
  it("single sign-on: signed in, its connections load", async () => {
    cmd.guacSignIn.mockResolvedValue({ kind: "SignedIn", username: "olivia" });
    await signIn("s1");
    await flush();
    expect(useRemote.getState().servers[0]?.state).toEqual({ kind: "SignedIn", username: "olivia" });
    expect(useRemote.getState().conns.s1).toEqual({ status: "loaded", list: [CONN] });
  });

  it("closing the window or a window already open is no error; a refusal is, in plain words", async () => {
    cmd.guacSignIn.mockRejectedValueOnce({ kind: "Cancelled", message: "Sign-in was cancelled", details: null });
    await signIn("s1");
    expect(useRemote.getState().signInError.s1).toBeNull();
    cmd.guacSignIn.mockRejectedValueOnce({
      kind: "SignInOpen",
      message: "The sign-in window is already open",
      details: null,
    });
    await signIn("s1");
    expect(useRemote.getState().signInError.s1).toBeNull();
    cmd.guacSignIn.mockRejectedValueOnce({
      kind: "AuthFailed",
      message: "The identity provider refused the sign-in.",
      details: null,
    });
    await signIn("s1");
    expect(useRemote.getState().signInError.s1).toBe("The identity provider refused the sign-in.");
  });

  it("a password server opens the app's form with the fields it asked for, and the answers go only to Rust", async () => {
    const fields = [
      { name: "username", kind: { kind: "Username" } },
      { name: "password", kind: { kind: "Password" } },
    ];
    cmd.guacSignIn.mockResolvedValueOnce({ kind: "Needs", fields });
    await signIn("s1");
    expect(useUi.getState().editor).toEqual({ kind: "guac-signin", serverId: "s1", fields });
    cmd.guacSignIn.mockResolvedValueOnce({ kind: "SignedIn", username: "ben" });
    const answers = [
      { name: "username", value: "ben" },
      { name: "password", value: "pw" },
    ];
    expect(await answerSignIn("s1", answers)).toEqual({ kind: "SignedIn", username: "ben" });
    expect(cmd.guacSignIn).toHaveBeenLastCalledWith("s1", answers);
    expect(JSON.stringify(useRemote.getState())).not.toContain("pw");
  });
});

describe("connections", () => {
  it("an expired sign-in while browsing asks to sign in again", async () => {
    cmd.guacConnections.mockRejectedValueOnce({ kind: "SignInNeeded", message: "Sign in again", details: null });
    useRemote.setState({ servers: [{ ...SERVER, state: { kind: "SignedIn", username: "ben" } }] });
    await loadConnections("s1");
    expect(useRemote.getState().servers[0]?.state).toEqual({ kind: "SignInNeeded" });
    expect(useRemote.getState().conns.s1).toBeUndefined();
  });

  it("an older load never overwrites a newer one", async () => {
    let first: (v: GuacConnection[]) => void = () => {};
    cmd.guacConnections.mockImplementationOnce(() => new Promise((r) => (first = r)));
    const a = loadConnections("s1");
    const b = loadConnections("s1");
    await b;
    first([{ ...CONN, name: "Stale" }]);
    await a;
    expect(useRemote.getState().conns.s1).toEqual({ status: "loaded", list: [CONN] });
  });

  it("follows sign-in changes: signed in loads, signed out clears", async () => {
    onGuacEvent({ server_id: "s1", state: { kind: "SignedIn", username: "ben" } });
    await flush();
    expect(useRemote.getState().conns.s1).toEqual({ status: "loaded", list: [CONN] });
    onGuacEvent({ server_id: "s1", state: { kind: "SignedOut" } });
    expect(useRemote.getState().conns.s1).toBeUndefined();
  });

  it("loading the list asks each server how it signs in", async () => {
    cmd.guacServers.mockResolvedValue([SERVER]);
    cmd.guacSignInMethod.mockResolvedValue({ kind: "SingleSignOn", idp_host: "login.microsoftonline.com" });
    useRemote.setState({ servers: [], methods: {} });
    await loadServers();
    await flush();
    expect(methodWords(useRemote.getState().methods.s1)).toBe("Signs in with Microsoft");
  });
});

it("says how a server signs in", () => {
  expect(methodWords({ kind: "Password" })).toBe("Username and password");
  expect(methodWords({ kind: "SingleSignOn", idp_host: "sso.corp.example" })).toBe("Signs in at sso.corp.example");
  // A look-alike is shown as it is, never as Microsoft.
  expect(methodWords({ kind: "SingleSignOn", idp_host: "login.microsoftonline.com.evil.example" })).toBe(
    "Signs in at login.microsoftonline.com.evil.example",
  );
  expect(methodWords({ kind: "SingleSignOn", idp_host: "evilmicrosoftonline.com" })).toBe(
    "Signs in at evilmicrosoftonline.com",
  );
  expect(methodWords({ kind: "Unknown", error: "x" })).toBeNull();
});
