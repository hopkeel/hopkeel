import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { GuacClipboard, GuacTunnelEvent } from "../../bindings";
import { DOUBLE_ESC_MS } from "./capture";
import { createRemote, KEYS, type Remote, type RemoteOpts } from "./remoteClient";
import type { TunnelIpc } from "./tunnel";

// jsdom draws nothing: a 2D context whose every method is a no-op is enough for the library's display.
const ctx2d = (): unknown =>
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

const enc = (s: string) => new TextEncoder().encode(s).buffer;
const flush = () => new Promise((r) => setTimeout(r, 0));

function harness(over: Partial<RemoteOpts> = {}) {
  const sent: string[] = [];
  let onData: (b: ArrayBuffer) => void = () => {};
  let onEnd: (e: GuacTunnelEvent) => void = () => {};
  const ipc: TunnelIpc = {
    open: async (_s, d, e) => {
      onData = d;
      onEnd = e;
      return "s1";
    },
    send: async (_id, data) => void sent.push(data),
    ack: async () => {},
    close: async () => {},
  };
  const states: string[] = [];
  const ends: unknown[] = [];
  const released = vi.fn();
  const opts: RemoteOpts = {
    ipc,
    size: () => ({ width: 800, height: 600, dpi: 96 }),
    clipboard: () => "Off",
    visible: () => true,
    onState: (s) => states.push(s),
    onEnd: (e) => ends.push(e),
    onRelease: released,
    captures: () => true,
    ...over,
  };
  const r = createRemote(opts);
  document.body.append(r.stage);
  return {
    r,
    sent,
    states,
    ends,
    released,
    data: (s: string) => onData(enc(s)),
    end: (e: GuacTunnelEvent) => onEnd(e),
  };
}

let remote: Remote | null = null;
beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(
    ctx2d as unknown as HTMLCanvasElement["getContext"], // why: a stand-in context for jsdom, which has none
  );
});
afterEach(() => {
  remote?.disconnect();
  remote = null;
  document.body.replaceChildren();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const keydown = (el: Element, key: string, code: string, init: KeyboardEventInit = {}) => {
  const e = new KeyboardEvent("keydown", { key, code, bubbles: true, cancelable: true, ...init });
  el.dispatchEvent(e);
  return e;
};

describe("a remote desktop client", () => {
  it("is up once the first frame is drawn", async () => {
    const h = harness();
    remote = h.r;
    h.r.connect();
    await flush();
    expect(h.states).toEqual([]);
    h.data("4.size,1.0,3.800,3.600;4.sync,1.7;");
    await flush();
    expect(h.states).toEqual(["up"]);
    expect(h.sent.join("")).toContain("4.sync,1.7;");
  });

  it("reports the server's end in its words", async () => {
    const h = harness();
    remote = h.r;
    h.r.connect();
    await flush();
    h.end({ kind: "Ended", message: "The session timed out." });
    expect(h.ends).toEqual([{ kind: "Ended", message: "The session timed out." }]);
  });

  it("sends a key combination pressed in order and released in reverse", async () => {
    const h = harness();
    remote = h.r;
    h.r.connect();
    await flush();
    h.r.sendKeys(KEYS.ctrlAltDel);
    await flush();
    await flush();
    const keys = h.sent.join("").match(/3\.key,\d+\.\d+,1\.[01];/g);
    expect(keys).toEqual([
      "3.key,5.65507,1.1;",
      "3.key,5.65513,1.1;",
      "3.key,5.65535,1.1;",
      "3.key,5.65535,1.0;",
      "3.key,5.65513,1.0;",
      "3.key,5.65507,1.0;",
    ]);
  });

  it("scales the display to fit the tab without scrolling, again when the desktop changes size", async () => {
    const h = harness();
    remote = h.r;
    h.r.connect();
    await flush();
    h.r.fit(400, 600);
    // A display not drawn yet has no size: nothing to scale.
    expect(h.r.scale()).toBe(1);
    h.data("4.size,1.0,3.800,3.600;4.sync,1.1;");
    await flush();
    expect(h.r.scale()).toBe(0.5);
    h.data("4.size,1.0,3.400,4.1200;4.sync,1.2;");
    await flush();
    expect(h.r.scale()).toBe(0.5);
    h.data("4.size,1.0,3.200,3.300;4.sync,1.3;");
    await flush();
    expect(h.r.scale()).toBe(2);
  });

  it("leaves keys the app already handled to the app", async () => {
    const h = harness();
    remote = h.r;
    h.r.connect();
    await flush();
    // The app's capture-phase handler takes a shortcut first (preventDefault): the desktop never sees it.
    const taken = (e: Event) => e.preventDefault();
    window.addEventListener("keydown", taken, true);
    keydown(h.r.stage, "w", "KeyW", { ctrlKey: true });
    window.removeEventListener("keydown", taken, true);
    keydown(h.r.stage, "F5", "F5");
    await flush();
    await flush();
    const keys = h.sent.join("").match(/3\.key,\d+\.\d+,1\.1;/g) ?? [];
    expect(keys).toEqual(["3.key,5.65474,1.1;"]);
  });

  it("releases the keyboard on Esc pressed twice, and not on one Esc or two far apart", () => {
    vi.useFakeTimers();
    const h = harness();
    remote = h.r;
    const tap = () => {
      keydown(h.r.stage, "Escape", "Escape");
      h.r.stage.dispatchEvent(new KeyboardEvent("keyup", { key: "Escape", code: "Escape", bubbles: true }));
    };
    tap();
    vi.advanceTimersByTime(DOUBLE_ESC_MS + 100);
    tap();
    expect(h.released).not.toHaveBeenCalled();
    vi.advanceTimersByTime(100);
    tap();
    expect(h.released).toHaveBeenCalledTimes(1);
    // The chord starts over: a third press is a first Esc again.
    vi.advanceTimersByTime(100);
    tap();
    expect(h.released).toHaveBeenCalledTimes(1);
  });

  it("shares no clipboard unless the server's switch is on", async () => {
    const write = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText: write }, configurable: true });
    const off = harness();
    remote = off.r;
    off.r.connect();
    await flush();
    off.data("9.clipboard,1.0,10.text/plain;4.blob,1.0,8.aGVsbG8=;3.end,1.0;");
    off.r.pushClipboard("secret");
    await flush();
    expect(write).not.toHaveBeenCalled();
    expect(off.sent.join("")).not.toContain("clipboard");
    off.r.disconnect();

    const on = harness({ clipboard: () => "Both" });
    remote = on.r;
    on.r.connect();
    await flush();
    on.data("9.clipboard,1.0,10.text/plain;4.blob,1.0,8.aGVsbG8=;3.end,1.0;");
    await flush();
    expect(write).toHaveBeenCalledWith("hello");
    on.r.pushClipboard("from here");
    await flush();
    await flush();
    expect(on.sent.join("")).toContain("9.clipboard");
    expect(on.sent.join("")).toContain(btoa("from here"));
  });

  it("drops a muted tab's sound", () => {
    const h = harness();
    remote = h.r;
    const got: string[] = [];
    const stream = { onblob: (d: string) => void got.push(d) };
    h.r.muteable(stream);
    stream.onblob("a");
    h.r.setMuted(true);
    stream.onblob("b");
    h.r.setMuted(false);
    stream.onblob("c");
    expect(got).toEqual(["a", "c"]);
  });

  // C1: the server's error or disconnect instruction makes the library disconnect; Rust's end, which follows the data,
  // must still reach the tab with the core's plain words.
  for (const [what, ins] of [
    ["an error", "5.error,10.Logged off,4.0519;"],
    ["a disconnect", "10.disconnect;"],
  ] as const)
    for (const when of ["after the first frame", "while connecting"] as const)
      it(`ends the tab on ${what} from the server ${when}, in the core's words`, async () => {
        const h = harness();
        remote = h.r;
        h.r.connect();
        await flush();
        if (when === "after the first frame") h.data("4.size,1.0,3.800,3.600;4.sync,1.7;");
        h.data(ins);
        await flush();
        h.end({ kind: "Ended", message: "The desktop closed the session." });
        expect(h.ends).toEqual([{ kind: "Ended", message: "The desktop closed the session." }]);
      });

  it("never reports an end after the tab let go of the session", async () => {
    const h = harness();
    remote = h.r;
    h.r.connect();
    await flush();
    h.r.disconnect();
    h.end({ kind: "Closed" });
    expect(h.ends).toEqual([]);
  });

  // C2: a key sent to the desktop does nothing else in the app (Tab never moves focus out of the display).
  it("prevents the default of every key it sends", async () => {
    const h = harness();
    remote = h.r;
    h.r.connect();
    await flush();
    // Keys with no character are judged on keydown.
    for (const [key, code] of [
      ["Tab", "Tab"],
      ["ArrowDown", "ArrowDown"],
      ["F5", "F5"],
    ] as const)
      expect(keydown(h.r.stage, key, code).defaultPrevented, key).toBe(true);
    // A printable key is judged on the keypress a browser sends next (the library waits for it to know the
    // character): that is what types or scrolls, and it is prevented.
    for (const [key, code] of [
      [" ", "Space"],
      ["a", "KeyA"],
    ] as const) {
      keydown(h.r.stage, key, code);
      const press = new KeyboardEvent("keypress", {
        key,
        code,
        charCode: key.charCodeAt(0),
        bubbles: true,
        cancelable: true,
      });
      h.r.stage.dispatchEvent(press);
      expect(press.defaultPrevented, key).toBe(true);
    }
    await flush();
    expect(h.sent.join("")).toContain("3.key,5.65289,1.1;"); // Tab reached the desktop
  });

  // I2: a connection that asks for credentials Hopkeel can't send ends in plain words, never sits in Connecting.
  it("ends a connection that asks for a user name and password, in plain words", async () => {
    const h = harness();
    remote = h.r;
    h.r.connect();
    await flush();
    h.data("8.required,8.username,8.password;");
    await flush();
    expect(h.ends).toHaveLength(1);
    const [e] = h.ends;
    expect(e).toMatchObject({ kind: "Failed", error: { kind: "CredentialsNeeded" } });
    expect(JSON.stringify(e)).toContain("asks for a user name and password");
    // Rust's own end after that is not a second end.
    h.end({ kind: "Closed" });
    expect(h.ends).toHaveLength(1);
  });

  // I3: the clipboard follows the switch as it is now, both ways.
  it("follows the clipboard switch live", async () => {
    const write = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText: write }, configurable: true });
    let share: GuacClipboard = "Both";
    const h = harness({ clipboard: () => share });
    remote = h.r;
    h.r.connect();
    await flush();
    share = "Off";
    h.data("9.clipboard,1.0,10.text/plain;4.blob,1.0,8.aGVsbG8=;3.end,1.0;");
    h.r.pushClipboard("secret");
    await flush();
    await flush();
    expect(write).not.toHaveBeenCalled();
    expect(h.sent.join("")).not.toContain("clipboard");
    share = "Both";
    h.data("9.clipboard,1.1,10.text/plain;4.blob,1.1,8.aGVsbG8=;3.end,1.1;");
    await flush();
    expect(write).toHaveBeenCalledWith("hello");
  });

  // G7: each direction on its own.
  it.each([
    ["ToThisComputer", true, false],
    ["ToRemote", false, true],
  ] as const)("with %s, passes text only that way", async (mode, here, there) => {
    const write = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText: write }, configurable: true });
    const h = harness({ clipboard: () => mode });
    remote = h.r;
    h.r.connect();
    await flush();
    h.data("9.clipboard,1.0,10.text/plain;4.blob,1.0,8.aGVsbG8=;3.end,1.0;");
    h.r.pushClipboard("from here");
    await flush();
    await flush();
    expect(write).toHaveBeenCalledTimes(here ? 1 : 0);
    expect(h.sent.join("").includes(btoa("from here"))).toBe(there);
  });

  // M10: a tab in the background never overwrites this device's clipboard.
  it("writes the desktop's clipboard here only while the tab is visible", async () => {
    const write = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText: write }, configurable: true });
    let shown = false;
    const h = harness({ clipboard: () => "Both", visible: () => shown });
    remote = h.r;
    h.r.connect();
    await flush();
    h.data("9.clipboard,1.0,10.text/plain;4.blob,1.0,8.aGVsbG8=;3.end,1.0;");
    await flush();
    expect(write).not.toHaveBeenCalled();
    shown = true;
    h.data("9.clipboard,1.1,10.text/plain;4.blob,1.1,8.aGVsbG8=;3.end,1.1;");
    await flush();
    expect(write).toHaveBeenCalledWith("hello");
  });

  // M2: Escape is held back: a tap sends one Escape on release; a hold releases the keyboard and sends nothing.
  it("sends one Esc to the desktop as typed; the chord's second Esc never reaches it", async () => {
    vi.useFakeTimers();
    const h = harness();
    remote = h.r;
    h.r.connect();
    await vi.advanceTimersByTimeAsync(0);
    const esc = (state: 0 | 1) =>
      (h.sent.join("").match(new RegExp(`3\\.key,5\\.65307,1\\.${state};`, "g")) ?? []).length;
    keydown(h.r.stage, "Escape", "Escape");
    await vi.advanceTimersByTimeAsync(20);
    expect(esc(1)).toBe(1); // straight away, not on release
    h.r.stage.dispatchEvent(new KeyboardEvent("keyup", { key: "Escape", code: "Escape", bubbles: true }));
    await vi.advanceTimersByTimeAsync(20);
    expect(esc(0)).toBe(1);
    keydown(h.r.stage, "Escape", "Escape");
    h.r.stage.dispatchEvent(new KeyboardEvent("keyup", { key: "Escape", code: "Escape", bubbles: true }));
    await vi.advanceTimersByTimeAsync(20);
    expect(h.released).toHaveBeenCalledTimes(1);
    expect([esc(1), esc(0)]).toEqual([1, 1]); // nothing more
  });

  // G7 review M5: Esc Esc is the chord only while capturing, and only bare.
  it("Esc Esc releases nothing with capture off or a modifier held; both reach the desktop", async () => {
    vi.useFakeTimers();
    let capturing = false;
    const h = harness({ captures: () => capturing });
    remote = h.r;
    h.r.connect();
    await vi.advanceTimersByTimeAsync(0);
    const esc = (init: KeyboardEventInit = {}) => {
      keydown(h.r.stage, "Escape", "Escape", init);
      h.r.stage.dispatchEvent(new KeyboardEvent("keyup", { key: "Escape", code: "Escape", bubbles: true, ...init }));
    };
    esc();
    esc();
    capturing = true;
    vi.advanceTimersByTime(DOUBLE_ESC_MS + 100);
    esc({ ctrlKey: true });
    esc({ ctrlKey: true });
    await vi.advanceTimersByTimeAsync(20);
    expect(h.released).not.toHaveBeenCalled();
    expect((h.sent.join("").match(/3\.key,5\.65307,1\.0;/g) ?? []).length).toBe(4);
  });

  // G7 review I1: the chord's keyup lands on whatever took focus; the next Esc must not be swallowed.
  it("an Esc after a chord whose keyup went elsewhere reaches the desktop down and up", async () => {
    vi.useFakeTimers();
    const h = harness();
    remote = h.r;
    h.r.connect();
    await vi.advanceTimersByTimeAsync(0);
    keydown(h.r.stage, "Escape", "Escape");
    h.r.stage.dispatchEvent(new KeyboardEvent("keyup", { key: "Escape", code: "Escape", bubbles: true }));
    keydown(h.r.stage, "Escape", "Escape");
    expect(h.released).toHaveBeenCalledTimes(1);
    // No keyup on the stage: it went to the button the release focused. Later, one Esc without a blur between.
    await vi.advanceTimersByTimeAsync(DOUBLE_ESC_MS + 100);
    h.sent.length = 0;
    keydown(h.r.stage, "Escape", "Escape");
    h.r.stage.dispatchEvent(new KeyboardEvent("keyup", { key: "Escape", code: "Escape", bubbles: true }));
    await vi.advanceTimersByTimeAsync(1000);
    const sent = h.sent.join("");
    expect((sent.match(/3\.key,5\.65307,1\.1;/g) ?? []).length).toBe(1);
    expect((sent.match(/3\.key,5\.65307,1\.0;/g) ?? []).length).toBe(1);
  });

  // G7: the Windows/Command key reaches the desktop as Super, alone and with another key.
  it("sends the Windows key as Super", async () => {
    vi.useFakeTimers();
    const h = harness();
    remote = h.r;
    h.r.connect();
    await vi.advanceTimersByTimeAsync(0);
    const up = (key: string, code: string, init: KeyboardEventInit = {}) =>
      h.r.stage.dispatchEvent(new KeyboardEvent("keyup", { key, code, bubbles: true, cancelable: true, ...init }));
    // A tap.
    keydown(h.r.stage, "Meta", "MetaLeft", { keyCode: 91, metaKey: true });
    up("Meta", "MetaLeft", { keyCode: 91 });
    await vi.advanceTimersByTimeAsync(20);
    // Super+E.
    keydown(h.r.stage, "Meta", "MetaLeft", { keyCode: 91, metaKey: true });
    keydown(h.r.stage, "e", "KeyE", { keyCode: 69, metaKey: true });
    up("e", "KeyE", { keyCode: 69, metaKey: true });
    up("Meta", "MetaLeft", { keyCode: 91 });
    await vi.advanceTimersByTimeAsync(20);
    const sent = h.sent.join("");
    expect(sent).toContain(`3.key,5.${0xffeb},1.1;`);
    expect(sent).toContain(`3.key,5.${0xffeb},1.0;`);
    expect(sent).not.toContain(`5.${0xffe7}`);
    expect(sent).toContain("3.key,3.101,1.1;"); // the E, with Super down
  });
});
