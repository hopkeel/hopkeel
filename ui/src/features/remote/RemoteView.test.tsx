import { act, cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { GuacServer } from "../../bindings";
import { useSessions, type RemoteTarget } from "../../state/sessions";
import type * as RemoteClient from "./remoteClient";
import type { Remote, RemoteOpts } from "./remoteClient";
import { enterFullscreen, grabKeyboard } from "./fullscreen";

const cmd = vi.hoisted(() => ({
  guacSignIn: vi.fn(),
  guacConnections: vi.fn(async () => []),
  guacGrabKeyboard: vi.fn(async (_on: boolean) => true),
}));
vi.mock("../../bindings", () => ({ commands: cmd, GUAC_EVENT: "guac" }));
const setFullscreen = vi.hoisted(() => vi.fn(async (_on: boolean) => {}));
// The window: whether the OS has it full screen, and its resize listener (G7 review M6).
const win = vi.hoisted(() => ({ full: false, resized: null as null | (() => void) }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    setFullscreen,
    isFullscreen: async () => win.full,
    onResized: async (cb: () => void) => {
      win.resized = cb;
      return () => void (win.resized = null);
    },
  }),
}));
// One test drives the real engine (G7 review I1), its tunnel recorded here.
const realEngine = vi.hoisted(() => ({ on: false, sent: [] as string[] }));

// The engine is stubbed at its module boundary (T-03): each connect makes one fake, kept here to drive.
type Fake = Remote & { opts: RemoteOpts; calls: string[] };
const engines = vi.hoisted(() => [] as Fake[]);
vi.mock("./remoteClient", async (orig) => {
  const real = await orig<typeof RemoteClient>();
  return {
    ...real,
    createRemote: (opts: RemoteOpts): Remote => {
      if (realEngine.on) {
        const ipc: RemoteOpts["ipc"] = {
          open: async () => "s1",
          send: async (_id, data) => void realEngine.sent.push(data),
          ack: async () => {},
          close: async () => {},
        };
        const f: Fake = Object.assign(real.createRemote({ ...opts, ipc }), { opts, calls: [] as string[] });
        engines.push(f);
        return f;
      }
      const calls: string[] = [];
      const stage = document.createElement("div");
      stage.tabIndex = 0;
      stage.className = "rd-display";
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
  useRemoteTabs.setState({
    capture: {},
    muted: {},
    reconnecting: {},
    retriedAt: {},
    notes: {},
    fullscreen: null,
    osGrab: false,
  });
  win.full = false;
  win.resized = null;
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
    await act(async () => {}); // the grab's answer
    expect(screen.getByRole("status")).toHaveTextContent(
      "Keys go to the remote desktop, the Windows key and Alt+Tab included. Press Esc Esc to use Hopkeel's shortcuts.",
    );
    await userEvent.click(screen.getByRole("button", { name: "More actions for Office RDP" }));
    const menu = await screen.findByRole("menu");
    await userEvent.click(within(menu).getByRole("menuitemcheckbox", { name: "Capture keyboard" }));
    expect(stage.dataset.keys).toBeUndefined();
    expect(localStorage.getItem("hopkeel.remote.captureHint")).toBe("1");
  });

  it("Esc Esc gives the keys back to the app, and focus to the keyboard control", () => {
    openTab();
    act(() => last().opts.onState("up"));
    act(() => last().stage.focus());
    expect(screen.getByText("Keyboard: captured · Esc Esc releases")).toBeInTheDocument();
    act(() => last().opts.onRelease());
    expect(last().calls).toContain("release");
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Capture keyboard" }));
    expect(screen.getByText("Keyboard: with Hopkeel")).toBeInTheDocument();
    expect(screen.getByText("Keys are back with Hopkeel. Click the desktop to type in it.")).toBeInTheDocument();
  });

  it("the strip's keyboard control releases and captures again", async () => {
    openTab();
    act(() => last().opts.onState("up"));
    act(() => last().stage.focus());
    await userEvent.click(screen.getByRole("button", { name: "Release keyboard" }));
    expect(last().calls).toContain("release");
    expect(document.activeElement).not.toBe(last().stage);
    await userEvent.click(screen.getByRole("button", { name: "Capture keyboard" }));
    expect(document.activeElement).toBe(last().stage);
  });

  // G7: the OS-level grab follows the display's focus, and lets go on every way out.
  it("grabs the keyboard only while the display has focus and captures it", async () => {
    const id = openTab();
    act(() => last().opts.onState("up"));
    act(() => last().stage.focus());
    await act(async () => {});
    expect(cmd.guacGrabKeyboard).toHaveBeenLastCalledWith(true);
    act(() => last().stage.blur());
    await act(async () => {});
    expect(cmd.guacGrabKeyboard).toHaveBeenLastCalledWith(false);
    // Capture off: focus takes nothing.
    act(() => useRemoteTabs.setState({ capture: { [id]: false } }));
    cmd.guacGrabKeyboard.mockClear();
    act(() => last().stage.focus());
    await act(async () => {});
    expect(cmd.guacGrabKeyboard).not.toHaveBeenCalled();
    // Captured again, then the pointer leaves the window (on X11 that is how a grab learns the window was left).
    act(() => useRemoteTabs.setState({ capture: { [id]: true } }));
    await act(async () => {});
    expect(cmd.guacGrabKeyboard).toHaveBeenLastCalledWith(true);
    act(() => void document.documentElement.dispatchEvent(new MouseEvent("mouseleave")));
    await act(async () => {});
    expect(cmd.guacGrabKeyboard).toHaveBeenLastCalledWith(false);
    act(() => void document.documentElement.dispatchEvent(new MouseEvent("mouseenter")));
    await act(async () => {});
    expect(cmd.guacGrabKeyboard).toHaveBeenLastCalledWith(true);
    // The tab leaves the screen.
    resizeTo(0, 0);
    await act(async () => {});
    expect(cmd.guacGrabKeyboard).toHaveBeenLastCalledWith(false);
  });

  it("lets go of the grab when the tab closes", async () => {
    openTab();
    act(() => last().opts.onState("up"));
    act(() => last().stage.focus());
    await act(async () => {});
    expect(cmd.guacGrabKeyboard).toHaveBeenLastCalledWith(true);
    cleanup();
    await act(async () => {});
    expect(cmd.guacGrabKeyboard).toHaveBeenLastCalledWith(false);
  });

  it("the toolbar sends Ctrl+Alt+Del and disconnects", async () => {
    const id = openTab();
    act(() => last().opts.onState("up"));
    const bar = screen.getByRole("toolbar", { name: "Office RDP session" });
    await userEvent.click(within(bar).getByRole("button", { name: "Send Ctrl+Alt+Del" }));
    expect(last().calls).toContain(`keys ${[0xffe3, 0xffe9, 0xffff].join("+")}`);
    await userEvent.click(within(bar).getByRole("button", { name: "Disconnect" }));
    expect(last().calls).toContain("disconnect");
    expect(session(id)?.state).toBe("closed");
  });

  it("shows where it is connected and the desktop's size", () => {
    openTab();
    act(() => last().opts.onState("up"));
    expect(screen.getByText("Connected via desktops.example")).toBeInTheDocument();
    act(() => last().opts.onDisplaySize?.(1920, 1080));
    expect(screen.getByText("1920 × 1080, scaled to fit")).toBeInTheDocument();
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

describe("full screen", () => {
  it("shows only the desktop, captures the keyboard, and exits from its bar", async () => {
    const id = openTab();
    act(() => last().opts.onState("up"));
    act(() => useRemoteTabs.setState({ capture: { [id]: false } }));
    await userEvent.click(screen.getByRole("button", { name: "Full screen" }));
    expect(setFullscreen).toHaveBeenLastCalledWith(true);
    expect(useRemoteTabs.getState().fullscreen).toBe(id);
    expect(useRemoteTabs.getState().capture[id]).toBe(true);
    expect(document.querySelector(".rd")).toHaveAttribute("data-full");
    // The bar names the session and offers the keyboard control; the strip is gone.
    const bar = screen.getByRole("toolbar", { name: "Office RDP session" });
    expect(within(bar).getByText("Office RDP")).toBeInTheDocument();
    expect(within(bar).getByRole("button", { name: /keyboard/ })).toBeInTheDocument();
    expect(screen.queryByText(/^Connected via/)).toBeNull();
    // Never a reconnect.
    expect(engines).toHaveLength(1);
    await userEvent.click(within(bar).getByRole("button", { name: "Exit full screen" }));
    expect(setFullscreen).toHaveBeenLastCalledWith(false);
    expect(useRemoteTabs.getState().fullscreen).toBeNull();
  });

  it("F11 from the tab's controls toggles it; from the display it goes to the desktop", async () => {
    const id = openTab();
    act(() => last().opts.onState("up"));
    const grip = screen.getByRole("button", { name: "Move toolbar" });
    grip.focus();
    await userEvent.keyboard("{F11}");
    expect(useRemoteTabs.getState().fullscreen).toBe(id);
    act(() => last().stage.focus());
    await userEvent.keyboard("{F11}");
    expect(useRemoteTabs.getState().fullscreen).toBe(id);
  });

  it("ends when the session ends, the tab is hidden, or the tab goes", () => {
    const id = openTab();
    act(() => last().opts.onState("up"));
    act(() => useRemoteTabs.setState({ fullscreen: id }));
    act(() => last().opts.onEnd({ kind: "Ended", message: "Logged off." }));
    expect(useRemoteTabs.getState().fullscreen).toBeNull();
    expect(setFullscreen).toHaveBeenLastCalledWith(false);

    act(() => useSessions.getState().reconnect(id));
    act(() => last().opts.onState("up"));
    act(() => useRemoteTabs.setState({ fullscreen: id }));
    resizeTo(0, 0);
    expect(useRemoteTabs.getState().fullscreen).toBeNull();

    resizeTo(1000, 600);
    act(() => useRemoteTabs.setState({ fullscreen: id }));
    cleanup();
    expect(useRemoteTabs.getState().fullscreen).toBeNull();
  });
});

describe("the clipboard panel", () => {
  const open = async () => {
    act(() => last().opts.onState("up"));
    await userEvent.click(screen.getByRole("button", { name: "Clipboard" }));
    return screen.findByRole("dialog", { name: "Clipboard" });
  };

  it("both ways: shows what the desktop copied, copies it here, and sends text", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    useRemote.setState({ servers: [{ ...SERVER, clipboard: "Both" }] });
    openTab();
    act(() => last().opts.onClipboardText?.("build/release.zip"));
    const panel = await open();
    expect(within(panel).getByText("synced both ways")).toBeInTheDocument();
    const box = within(panel).getByLabelText("Remote clipboard");
    expect(box).toHaveValue("build/release.zip");
    await userEvent.click(within(panel).getByRole("button", { name: "Copy to this computer" }));
    expect(writeText).toHaveBeenCalledWith("build/release.zip");
    await userEvent.clear(box);
    await userEvent.type(box, "hello");
    await userEvent.click(within(panel).getByRole("button", { name: "Send text" }));
    expect(last().calls).toContain("clip hello");
  });

  it.each([
    ["ToThisComputer", "from the remote to this computer", true, false],
    ["ToRemote", "from this computer to the remote", false, true],
    ["Off", "not shared", false, false],
  ] as const)("%s: says so and offers only that way", async (mode, words, here, there) => {
    useRemote.setState({ servers: [{ ...SERVER, clipboard: mode }] });
    openTab();
    act(() => last().opts.onClipboardText?.("text"));
    const panel = await open();
    expect(within(panel).getByText(words)).toBeInTheDocument();
    const copy = within(panel).getByRole("button", { name: "Copy to this computer" });
    const send = within(panel).getByRole("button", { name: "Send text" });
    expect(copy).toHaveProperty("disabled", !here);
    expect(send).toHaveProperty("disabled", !there);
  });
});

// G7 review fix round.
describe("the keyboard, end to end", () => {
  const esc = (type: "keydown" | "keyup", target: Element) =>
    target.dispatchEvent(
      new KeyboardEvent(type, { key: "Escape", code: "Escape", keyCode: 27, bubbles: true, cancelable: true }),
    );
  const pause = (ms: number) => act(async () => void (await new Promise((r) => setTimeout(r, ms))));

  it("after Esc Esc, focus back on the desktop and one Esc: it reaches the remote down and up once", async () => {
    realEngine.on = true;
    realEngine.sent.length = 0;
    // jsdom has no 2D canvas: a context that does nothing, for the real display.
    const ctx = () =>
      new Proxy(
        {},
        {
          get: (_, k) =>
            k === "getImageData" || k === "createImageData"
              ? () => ({ data: new Uint8ClampedArray(4), width: 1, height: 1 })
              : k === "canvas"
                ? document.createElement("canvas")
                : () => {},
          set: () => true,
        },
      );
    const canvas = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockImplementation(ctx as unknown as HTMLCanvasElement["getContext"]); // why: a stand-in context for jsdom
    try {
      openTab();
      await pause(20);
      act(() => last().opts.onState("up"));
      const stage = last().stage;
      act(() => stage.focus());
      act(() => void esc("keydown", stage));
      act(() => void esc("keyup", stage));
      act(() => void esc("keydown", stage));
      // The release gave focus to the keyboard control, so the chord's keyup lands there.
      const toggle = screen.getByRole("button", { name: "Capture keyboard" });
      expect(document.activeElement).toBe(toggle);
      act(() => void esc("keyup", toggle));
      await pause(20);
      realEngine.sent.length = 0;
      act(() => stage.focus());
      act(() => void esc("keydown", stage));
      await pause(20);
      act(() => void esc("keyup", stage));
      // Past the point the keyboard would start repeating a key held down (500 ms).
      await pause(700);
      const n = (state: 0 | 1) =>
        (realEngine.sent.join("").match(new RegExp(`3\\.key,5\\.65307,1\\.${state};`, "g")) ?? []).length;
      expect([n(1), n(0)]).toEqual([1, 1]);
    } finally {
      realEngine.on = false;
      cleanup();
      canvas.mockRestore();
    }
  });

  it("the hint promises the system's shortcuts only when the window holds the grab", async () => {
    cmd.guacGrabKeyboard.mockResolvedValue(false);
    openTab();
    act(() => last().opts.onState("up"));
    act(() => last().stage.focus());
    await act(async () => {});
    expect(screen.getByRole("status")).toHaveTextContent(
      "Keys typed in the desktop go to the remote. Press Esc Esc to give them back to Hopkeel.",
    );
    cmd.guacGrabKeyboard.mockResolvedValue(true);
    act(() => last().stage.blur());
    act(() => last().stage.focus());
    await act(async () => {});
    expect(screen.getByRole("status")).toHaveTextContent(
      "Keys go to the remote desktop, the Windows key and Alt+Tab included. Press Esc Esc to use Hopkeel's shortcuts.",
    );
  });

  it("renews a wanted grab every 2 s, and stops when it is let go", async () => {
    vi.useFakeTimers();
    try {
      openTab();
      act(() => last().opts.onState("up"));
      act(() => last().stage.focus());
      await act(async () => {});
      cmd.guacGrabKeyboard.mockClear();
      await act(async () => void (await vi.advanceTimersByTimeAsync(4100)));
      expect(cmd.guacGrabKeyboard.mock.calls).toEqual([[true], [true]]);
      act(() => last().stage.blur());
      await act(async () => {});
      cmd.guacGrabKeyboard.mockClear();
      await act(async () => void (await vi.advanceTimersByTimeAsync(6000)));
      expect(cmd.guacGrabKeyboard).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("full screen, more", () => {
  it("in split view only the pane put in full screen covers the window", async () => {
    const a = openTab();
    act(() => last().opts.onState("up"));
    openTab();
    act(() => last().opts.onState("up"));
    const views = [...document.querySelectorAll(".rd")];
    expect(views).toHaveLength(2);
    act(() => enterFullscreen(a));
    expect(views.map((v) => v.hasAttribute("data-full"))).toEqual([true, false]);
    expect(engines).toHaveLength(2);
  });

  it("Esc Esc in full screen gives focus to the bar's keyboard control, which shows the bar", () => {
    const id = openTab();
    act(() => last().opts.onState("up"));
    act(() => enterFullscreen(id));
    act(() => last().stage.focus());
    act(() => last().opts.onRelease());
    const bar = screen.getByRole("toolbar", { name: "Office RDP session" });
    expect(document.activeElement).toBe(within(bar).getByRole("button", { name: "Capture keyboard" }));
    expect(bar.matches(":focus-within")).toBe(true);
    expect(useRemoteTabs.getState().fullscreen).toBe(id);
  });

  // A let-go with nothing held once left the call queue stuck, and every later grab was dropped.
  it("a let-go with nothing to let go of never blocks the next grab", async () => {
    act(() => grabKeyboard(false));
    act(() => grabKeyboard(false));
    await act(async () => {});
    act(() => grabKeyboard(true));
    await act(async () => {});
    expect(cmd.guacGrabKeyboard).toHaveBeenLastCalledWith(true);
    act(() => grabKeyboard(false));
    await act(async () => {});
    expect(cmd.guacGrabKeyboard).toHaveBeenLastCalledWith(false);
  });

  // G7 review R3-3: a wish that lands while the queue winds down, at every point of that gap, is still sent.
  it("a wish made while the call queue winds down is still sent", async () => {
    const settle = () => act(async () => void (await new Promise((r) => setTimeout(r, 0))));
    for (let n = 0; n < 8; n++) {
      cmd.guacGrabKeyboard.mockImplementationOnce(async () => {
        let p = Promise.resolve();
        for (let i = 0; i < n; i++) p = p.then(() => {});
        void p.then(() => grabKeyboard(false));
        return true;
      });
      act(() => grabKeyboard(true));
      await settle();
      expect(cmd.guacGrabKeyboard, `the let-go after ${n} microtasks`).toHaveBeenLastCalledWith(false);
    }
  });

  // G7 review R2-1: the full-screen resize arrived before the listener; the exit is still noticed.
  it("notices the window leaving full screen when it was full screen before the listener attached", async () => {
    const id = openTab();
    act(() => last().opts.onState("up"));
    win.full = true;
    act(() => enterFullscreen(id));
    await act(async () => {});
    await act(async () => {});
    win.full = false;
    await act(async () => win.resized?.());
    expect(useRemoteTabs.getState().fullscreen).toBeNull();
  });

  // G7 review R2-2: each renewal's answer sets the hint, so a grab the system dropped stops the promise, and one taken
  // again brings it back.
  it("the hint follows each renewal's answer", async () => {
    vi.useFakeTimers();
    try {
      openTab();
      act(() => last().opts.onState("up"));
      act(() => last().stage.focus());
      await act(async () => void (await vi.advanceTimersByTimeAsync(10)));
      expect(screen.getByRole("status")).toHaveTextContent("the Windows key and Alt+Tab included");
      cmd.guacGrabKeyboard.mockResolvedValue(false);
      await act(async () => void (await vi.advanceTimersByTimeAsync(2100)));
      expect(screen.getByRole("status")).toHaveTextContent("Keys typed in the desktop go to the remote.");
      cmd.guacGrabKeyboard.mockResolvedValue(true);
      await act(async () => void (await vi.advanceTimersByTimeAsync(2000)));
      expect(screen.getByRole("status")).toHaveTextContent("the Windows key and Alt+Tab included");
    } finally {
      vi.useRealTimers();
    }
  });

  it("the window leaving OS full screen by itself ends ours", async () => {
    const id = openTab();
    act(() => last().opts.onState("up"));
    act(() => enterFullscreen(id));
    await act(async () => {});
    // The resize on the way in, before the window is full screen, doesn't count.
    await act(async () => win.resized?.());
    expect(useRemoteTabs.getState().fullscreen).toBe(id);
    win.full = true;
    await act(async () => win.resized?.());
    win.full = false;
    await act(async () => win.resized?.());
    expect(useRemoteTabs.getState().fullscreen).toBeNull();
  });
});
