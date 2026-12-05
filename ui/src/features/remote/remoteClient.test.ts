import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { GuacTunnelEvent } from "../../bindings";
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
    clipboard: false,
    onState: (s) => states.push(s),
    onEnd: (e) => ends.push(e),
    onRelease: released,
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

  it("releases the keyboard when Escape is held for a second, and not on a tap", () => {
    vi.useFakeTimers();
    const h = harness();
    remote = h.r;
    keydown(h.r.stage, "Escape", "Escape");
    h.r.stage.dispatchEvent(new KeyboardEvent("keyup", { key: "Escape", code: "Escape", bubbles: true }));
    vi.advanceTimersByTime(1500);
    expect(h.released).not.toHaveBeenCalled();
    keydown(h.r.stage, "Escape", "Escape");
    vi.advanceTimersByTime(1000);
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

    const on = harness({ clipboard: true });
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
});
