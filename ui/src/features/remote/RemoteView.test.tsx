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
        connect: () => {
          calls.push("connect");
          opts.size(); // as the real tunnel does: the display opens at the tab's size
        },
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

// jsdom lays nothing out: every observed box is 1000 × 600 until a test resizes it.
const observers = new Set<FakeObserver>();
class FakeObserver {
  constructor(private cb: ResizeObserverCallback) {}
  fire(width: number, height: number) {
    this.cb([{ contentRect: { width, height } } as ResizeObserverEntry], this as unknown as ResizeObserver); // why: only contentRect is read
  }
  observe() {
    observers.add(this);
    this.fire(1000, 600);
  }
  unobserve() {}
  disconnect() {
    observers.delete(this);
  }
}
vi.stubGlobal("ResizeObserver", FakeObserver);
const resizeTo = (w: number, h: number) => act(() => observers.forEach((o) => o.fire(w, h)));

const SERVER: GuacServer = {
  id: "srv",
  name: "Work desktops",
  url: "https://desktops.example/",
  stay_signed_in: false,
  can_stay_signed_in: true,
  clipboard: "Off",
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
  useRemoteTabs.setState({ capture: {}, muted: {}, reconnecting: {}, retriedAt: {} });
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
    act(() => last().opts.onEnd({ kind: "Dropped", message: "The desktop couldn't be reached." }));
    expect(session(id)?.state).toBe("connecting");
    expect(screen.getByRole("status")).toHaveTextContent("Reconnecting to Office RDP…");
    expect(engines).toHaveLength(2);
    act(() => last().opts.onEnd({ kind: "Dropped", message: "The desktop couldn't be reached." }));
    expect(session(id)?.state).toBe("closed");
    expect(engines).toHaveLength(2);
    expect(screen.getByText("The desktop couldn't be reached.")).toBeInTheDocument();
  });

  // I1: only a real drop is retried; an end the desktop or server chose never is.
  it("an end the desktop chose is never retried (logoff, opened elsewhere, timed out)", () => {
    const id = openTab();
    act(() => last().opts.onState("up"));
    act(() =>
      last().opts.onEnd({
        kind: "Ended",
        message: "The desktop closed the session because it was opened somewhere else.",
      }),
    );
    expect(engines).toHaveLength(1);
    expect(session(id)?.state).toBe("closed");
    expect(screen.getByText(/opened somewhere else/)).toBeInTheDocument();
  });

  it("the retry isn't re-armed by its own success: once per drop, again only after a minute up or a Reconnect", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(0);
    const id = openTab();
    act(() => last().opts.onState("up"));
    act(() => last().opts.onEnd({ kind: "Dropped", message: "Couldn't reach desktops.example." }));
    expect(engines).toHaveLength(2);
    act(() => last().opts.onState("up")); // the retry came up
    vi.setSystemTime(10_000);
    act(() => last().opts.onEnd({ kind: "Dropped", message: "Couldn't reach desktops.example." }));
    expect(engines).toHaveLength(2); // a second drop soon after: stays ended
    expect(session(id)?.state).toBe("closed");
    // The user reconnects: a later drop gets its one try again.
    act(() => useSessions.getState().reconnect(id));
    act(() => last().opts.onState("up"));
    act(() => last().opts.onEnd({ kind: "Dropped", message: "x" }));
    expect(engines).toHaveLength(4);
    act(() => last().opts.onState("up"));
    // Up for over a minute: a new drop is a new drop.
    vi.setSystemTime(100_000);
    act(() => last().opts.onEnd({ kind: "Dropped", message: "x" }));
    expect(engines).toHaveLength(5);
    vi.useRealTimers();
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

  // I3: the clipboard follows the switch as it is now, as the core's filter does.
  it("follows the clipboard switch live, and reads this device's clipboard only while it is on", async () => {
    const readText = vi.fn(async () => "copied here");
    Object.defineProperty(navigator, "clipboard", { value: { readText }, configurable: true });
    openTab();
    act(() => last().opts.onState("up"));
    expect(last().opts.clipboard()).toBe("Off");
    last().stage.dispatchEvent(new Event("pointerdown"));
    expect(readText).not.toHaveBeenCalled();
    act(() => useRemote.setState({ servers: [{ ...SERVER, clipboard: "Both" }] }));
    expect(last().opts.clipboard()).toBe("Both");
    last().stage.dispatchEvent(new Event("pointerdown"));
    await act(async () => {});
    expect(readText).toHaveBeenCalledTimes(1);
    expect(last().calls).toContain("clip copied here");
    act(() => useRemote.setState({ servers: [{ ...SERVER, clipboard: "Off" }] }));
    last().stage.dispatchEvent(new Event("pointerdown"));
    expect(readText).toHaveBeenCalledTimes(1);
    // G7: remote to this computer only never reads this device's clipboard.
    act(() => useRemote.setState({ servers: [{ ...SERVER, clipboard: "ToThisComputer" }] }));
    last().stage.dispatchEvent(new Event("pointerdown"));
    await act(async () => {});
    expect(readText).toHaveBeenCalledTimes(1);
  });

  it("tells the engine whether the tab is on screen (a background tab writes no clipboard)", () => {
    openTab();
    expect(last().opts.visible()).toBe(true);
    resizeTo(0, 0);
    expect(last().opts.visible()).toBe(false);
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
    resizeTo(1200, 700);
    act(() => vi.advanceTimersByTime(1000));
    expect(last().calls).toContain("fit 1200x700");
    expect(last().calls).toContain(`resize ${1200 * devicePixelRatio}x${700 * devicePixelRatio}`);
    useSessions.setState({ sessions: {} });
    openTab({ ...RDP, protocol: "vnc" });
    act(() => last().opts.onState("up"));
    resizeTo(1300, 800);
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

  // M3: no display update for a size the desktop already has. N3 (lead): a change of pixel ratio never drops the live
  // session; it sends the new device-pixel size, and the new dpi (which only a handshake carries) waits for the next
  // connect.
  it("skips sizes already sent, and follows a change of pixel ratio without reconnecting", () => {
    vi.useFakeTimers();
    const listeners: (() => void)[] = [];
    vi.stubGlobal("matchMedia", (q: string) => ({
      media: q,
      matches: true,
      addEventListener: (_: string, f: () => void) => void listeners.push(f),
      removeEventListener: (_: string, f: () => void) => listeners.splice(listeners.indexOf(f) >>> 0, 1),
    }));
    const dpr = window.devicePixelRatio;
    const resizes = () => last().calls.filter((c) => c.startsWith("resize"));
    try {
      const id = openTab();
      act(() => last().opts.onState("up"));
      act(() => vi.advanceTimersByTime(1000));
      expect(resizes()).toEqual([]); // the size it opened with
      resizeTo(0, 0); // hidden
      resizeTo(1000, 600); // shown again, same size
      act(() => vi.advanceTimersByTime(1000));
      expect(resizes()).toEqual([]);
      Object.defineProperty(window, "devicePixelRatio", { value: 2, configurable: true });
      act(() => listeners.forEach((f) => f()));
      act(() => vi.advanceTimersByTime(1000));
      expect(resizes()).toEqual(["resize 2000x1200"]);
      expect(engines).toHaveLength(1);
      expect(screen.queryByText(/Reconnecting/)).toBeNull();
      // The next connect opens with the new dpi.
      act(() => useSessions.getState().reconnect(id));
      expect(engines).toHaveLength(2);
      expect(last().opts.size()).toEqual({ width: 2000, height: 1200, dpi: 192 });
    } finally {
      Object.defineProperty(window, "devicePixelRatio", { value: dpr, configurable: true });
      vi.unstubAllGlobals();
      vi.stubGlobal("ResizeObserver", FakeObserver);
      vi.useRealTimers();
    }
  });

  // M4: a list that failed to load is not a removed server.
  it("a server list that failed to load says so with Retry, not that the server was removed", async () => {
    useRemote.setState({ servers: [], loaded: true, error: "Couldn't read the server list." });
    const id = openTab();
    expect(screen.queryByText(/no longer in Settings/)).toBeNull();
    expect(screen.getByText("Couldn't load your remote desktop servers.")).toBeInTheDocument();
    const servers = vi.fn(async () => [SERVER]);
    Object.assign(cmd, { guacServers: servers });
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(servers).toHaveBeenCalled();
    expect(session(id)?.state).toBe("connecting");
    expect(engines).toHaveLength(1);
  });

  // M9: the display takes focus on open, even from a row in a now-hidden panel; on end, the way back does.
  it("focuses the display on open, and Reconnect or Sign in on end", async () => {
    const hidden = document.createElement("div");
    hidden.hidden = true;
    const row = document.createElement("button");
    hidden.append(row);
    document.body.append(hidden);
    row.focus();
    openTab();
    act(() => last().opts.onState("up"));
    expect(document.activeElement).toBe(last().stage);
    act(() => last().opts.onEnd({ kind: "Ended", message: "The desktop closed the session." }));
    expect(screen.getByRole("button", { name: "Reconnect" })).toHaveFocus();
    hidden.remove();

    useSessions.setState({ sessions: {} });
    openTab();
    act(() => last().stage.focus());
    act(() => last().opts.onEnd({ kind: "SignInNeeded" }));
    expect(screen.getByRole("button", { name: "Sign in again to Work desktops" })).toHaveFocus();
  });

  it("a background tab coming up never takes focus", () => {
    const input = document.createElement("input");
    document.body.append(input);
    input.focus();
    openTab();
    resizeTo(0, 0);
    act(() => last().opts.onState("up"));
    expect(document.activeElement).toBe(input);
    input.remove();
  });
});
