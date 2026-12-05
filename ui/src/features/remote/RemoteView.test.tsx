import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { GuacServer } from "../../bindings";
import { useSessions, type RemoteTarget } from "../../state/sessions";
import type * as RemoteClient from "./remoteClient";
import type { Remote, RemoteOpts } from "./remoteClient";

const cmd = vi.hoisted(() => ({ guacSignIn: vi.fn(), guacConnections: vi.fn(async () => []) }));
vi.mock("../../bindings", () => ({ commands: cmd, GUAC_EVENT: "guac" }));

// The engine is stubbed at its module boundary (T-03): each connect makes one fake, kept here to drive.
type Fake = Remote & { opts: RemoteOpts; calls: string[] };
const engines = vi.hoisted(() => [] as Fake[]);
vi.mock("./remoteClient", async (orig) => {
  const real = await orig<typeof RemoteClient>();
  return {
    ...real,
    createRemote: (opts: RemoteOpts): Remote => {
      const calls: string[] = [];
      const stage = document.createElement("div");
      stage.tabIndex = 0;
      const f: Fake = {
        opts,
        calls,
        stage,
        connect: () => void calls.push("connect"),
        disconnect: () => void calls.push("disconnect"),
        fit: (w, h) => void calls.push(`fit ${w}x${h}`),
        scale: () => 1,
        displaySize: () => ({ width: 0, height: 0 }),
        resize: (w, h) => void calls.push(`resize ${w}x${h}`),
        sendKeys: (k) => void calls.push(`keys ${k.join("+")}`),
        releaseKeys: () => void calls.push("release"),
        pushClipboard: (t) => void calls.push(`clip ${t}`),
        setMuted: (m) => void calls.push(`muted ${m}`),
        muteable: () => {},
      };
      engines.push(f);
      return f;
    },
  };
});

const { RemoteView } = await import("./RemoteView");
const { useRemote } = await import("./store");
const { useRemoteTabs } = await import("./tabState");

// jsdom lays nothing out: every observed box is 1000 × 600.
class FakeObserver {
  constructor(private cb: ResizeObserverCallback) {}
  observe() {
    this.cb([{ contentRect: { width: 1000, height: 600 } } as ResizeObserverEntry], this as unknown as ResizeObserver); // why: only contentRect is read
  }
  unobserve() {}
  disconnect() {}
}
vi.stubGlobal("ResizeObserver", FakeObserver);

const SERVER: GuacServer = {
  id: "srv",
  name: "Work desktops",
  url: "https://desktops.example/",
  stay_signed_in: false,
  can_stay_signed_in: true,
  share_clipboard: false,
  state: { kind: "SignedIn", username: "ben" },
};
const RDP: RemoteTarget = {
  serverId: "srv",
  serverName: "Work desktops",
  dataSource: "postgresql",
  connectionId: "1",
  protocol: "rdp",
};

function openTab(remote: RemoteTarget = RDP) {
  const id = useSessions.getState().open({ remote }, "Office RDP");
  render(<RemoteView sessionId={id} />);
  return id;
}
const last = () => {
  const e = engines[engines.length - 1];
  if (!e) throw new Error("no engine");
  return e;
};
const session = (id: string) => useSessions.getState().sessions[id];

beforeEach(() => {
  engines.length = 0;
  useSessions.setState({ sessions: {} });
  useRemote.setState({ servers: [SERVER], loaded: true, error: null, conns: {}, methods: {}, signInError: {} });
  useRemoteTabs.setState({ capture: {}, muted: {} });
  localStorage.clear();
  vi.clearAllMocks();
});

describe("a remote desktop tab", () => {
  it("connects at the tab's size and says so in words that name the connection", () => {
    openTab();
    expect(screen.getByRole("status")).toHaveTextContent("Connecting to Office RDP…");
    expect(screen.getByRole("application", { name: "Remote desktop: Office RDP" })).toBeInTheDocument();
    expect(last().calls).toContain("connect");
    // Device pixels and density follow the screen's pixel ratio.
    expect(last().opts.size()).toEqual({
      width: 1000 * devicePixelRatio,
      height: 600 * devicePixelRatio,
      dpi: 96 * devicePixelRatio,
    });
  });

  it("is connected once the first frame is drawn", () => {
    const id = openTab();
    act(() => last().opts.onState("up"));
    expect(session(id)?.state).toBe("up");
    expect(screen.queryByText("Connecting to Office RDP…")).toBeNull();
  });

  it("an ended session says why and reconnects on request", async () => {
    const id = openTab();
    act(() => last().opts.onEnd({ kind: "Ended", message: "The desktop closed the session." }));
    expect(session(id)?.state).toBe("closed");
    // Ended, not failed: the tab shows a closed session, as an SSH session that ends.
    expect(session(id)?.error).toBeNull();
    expect(screen.getByText("The desktop closed the session.")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Reconnect" }));
    expect(engines).toHaveLength(2);
    expect(engines[0]?.calls).toContain("disconnect");
    expect(last().calls).toContain("connect");
  });

  it("a session that drops tries once on its own, then stops", () => {
    const id = openTab();
    act(() => last().opts.onState("up"));
    act(() => last().opts.onEnd({ kind: "Ended", message: "The desktop couldn't be reached." }));
    expect(session(id)?.state).toBe("connecting");
    expect(screen.getByRole("status")).toHaveTextContent("Reconnecting to Office RDP…");
    expect(engines).toHaveLength(2);
    act(() => last().opts.onEnd({ kind: "Ended", message: "The desktop couldn't be reached." }));
    expect(session(id)?.state).toBe("closed");
    expect(engines).toHaveLength(2);
    expect(screen.getByText("The desktop couldn't be reached.")).toBeInTheDocument();
  });

  it("a closed tab never tries again", () => {
    openTab();
    act(() => last().opts.onState("up"));
    act(() => last().opts.onEnd({ kind: "Closed" }));
    expect(engines).toHaveLength(1);
    expect(screen.getByText("The session ended.")).toBeInTheDocument();
  });

  it("signing out of the server closes its tab into the sign-in prompt", () => {
    openTab();
    act(() => last().opts.onState("up"));
    // The backend's sign-out: the state goes out first, then the relay ends the tunnel as Closed.
    act(() => useRemote.setState({ servers: [{ ...SERVER, state: { kind: "SignedOut" } }] }));
    act(() => last().opts.onEnd({ kind: "Closed" }));
    expect(engines).toHaveLength(1);
    expect(screen.getByText("Sign in to Work desktops to reconnect.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign in" })).toBeInTheDocument();
  });

  it("removing the server closes its tab and says so, with nothing to retry", () => {
    openTab();
    act(() => last().opts.onState("up"));
    act(() => useRemote.setState({ servers: [] }));
    act(() => last().opts.onEnd({ kind: "Closed" }));
    expect(screen.getByText("Work desktops is no longer in Settings › Remote desktop.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Reconnect|Sign in/ })).toBeNull();
  });

  it("an expired sign-in asks to sign in again in place, then reopens the session", async () => {
    cmd.guacSignIn.mockResolvedValue({ kind: "SignedIn", username: "ben" });
    const id = openTab();
    act(() => last().opts.onEnd({ kind: "SignInNeeded" }));
    await userEvent.click(screen.getByRole("button", { name: "Sign in again to Work desktops" }));
    expect(cmd.guacSignIn).toHaveBeenCalledWith("srv", []);
    expect(session(id)?.state).toBe("connecting");
    expect(engines).toHaveLength(2);
  });

  it("sends key combinations from the Send keys menu", async () => {
    openTab();
    act(() => last().opts.onState("up"));
    await userEvent.click(screen.getByRole("button", { name: "Send keys" }));
    await userEvent.click(await screen.findByRole("menuitem", { name: "Ctrl+Alt+Del" }));
    expect(last().calls).toContain("keys 65507+65513+65535");
  });

  it("captures the keyboard by default; the menu turns it off and the hint shows once", async () => {
    openTab();
    act(() => last().opts.onState("up"));
    const stage = last().stage;
    expect(stage.dataset.keys).toBe("captured");
    act(() => stage.focus());
    expect(screen.getByText("Keys go to the remote desktop. Hold Esc to use Hopkeel's shortcuts.")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "More actions for Office RDP" }));
    const menu = await screen.findByRole("menu");
    await userEvent.click(within(menu).getByRole("menuitemcheckbox", { name: "Capture keyboard" }));
    expect(stage.dataset.keys).toBeUndefined();
    expect(localStorage.getItem("hopkeel.remote.captureHint")).toBe("1");
  });

  it("holding Escape gives the keys back to the app", () => {
    openTab();
    act(() => last().opts.onState("up"));
    act(() => last().stage.focus());
    act(() => last().opts.onRelease());
    expect(last().calls).toContain("release");
    expect(document.activeElement).not.toBe(last().stage);
    expect(screen.getByText("Keys are back with Hopkeel. Click the desktop to type in it.")).toBeInTheDocument();
  });

  it("shares no clipboard unless the server's switch is on", () => {
    openTab();
    expect(last().opts.clipboard).toBe(false);
    useRemote.setState({ servers: [{ ...SERVER, share_clipboard: true }] });
    useSessions.setState({ sessions: {} });
    openTab();
    expect(last().opts.clipboard).toBe(true);
  });

  it("mutes this tab's sound from the menu", async () => {
    openTab();
    act(() => last().opts.onState("up"));
    await userEvent.click(screen.getByRole("button", { name: "More actions for Office RDP" }));
    await userEvent.click(await screen.findByRole("menuitemcheckbox", { name: "Mute sound" }));
    expect(last().calls).toContain("muted true");
  });

  it("asks a desktop for the tab's size, but letterboxes VNC", () => {
    vi.useFakeTimers();
    openTab();
    act(() => last().opts.onState("up"));
    act(() => vi.advanceTimersByTime(1000));
    expect(last().calls).toContain("fit 1000x600");
    expect(last().calls).toContain(`resize ${1000 * devicePixelRatio}x${600 * devicePixelRatio}`);
    useSessions.setState({ sessions: {} });
    openTab({ ...RDP, protocol: "vnc" });
    act(() => last().opts.onState("up"));
    act(() => vi.advanceTimersByTime(1000));
    expect(last().calls).toContain("fit 1000x600");
    expect(last().calls.some((c) => c.startsWith("resize"))).toBe(false);
    vi.useRealTimers();
  });

  it("a restored tab on a signed-out server asks to sign in, then connects", async () => {
    cmd.guacSignIn.mockResolvedValue({ kind: "SignedIn", username: "ben" });
    useRemote.setState({ servers: [{ ...SERVER, state: { kind: "SignedOut" } }] });
    const [id] = useSessions
      .getState()
      .restore([{ target: { hostId: null, quick: null, remote: RDP }, title: "Office RDP", pinned: false }]);
    if (!id) throw new Error("no tab");
    render(<RemoteView sessionId={id} />);
    act(() => useSessions.getState().reconnect(id)); // opened
    expect(engines).toHaveLength(0);
    expect(screen.getByText("Sign in to Work desktops to reconnect.")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Sign in" }));
    expect(cmd.guacSignIn).toHaveBeenCalledWith("srv", []);
    expect(engines).toHaveLength(1);
    expect(last().calls).toContain("connect");
  });

  it("waits for the server list before deciding, and never stores a token on the tab", () => {
    useRemote.setState({ loaded: false, servers: [] });
    const id = openTab();
    expect(engines).toHaveLength(0);
    expect(screen.getByRole("status")).toHaveTextContent("Connecting to Office RDP…");
    act(() => useRemote.setState({ loaded: true, servers: [SERVER] }));
    expect(engines).toHaveLength(1);
    expect(JSON.stringify(useSessions.getState().sessions[id])).not.toMatch(/token/i);
  });
});
