import { afterEach, describe, expect, it, vi } from "vitest";
import type { GuacTunnelEvent } from "../../bindings";
import { Guacamole } from "./guacamole";
import { END_WAIT_MS, SEND_MAX, createTunnel, type TunnelEnd, type TunnelIpc } from "./tunnel";

const enc = (s: string) => {
  const u = new TextEncoder().encode(s);
  return u.buffer.slice(u.byteOffset, u.byteOffset + u.byteLength);
};
const flush = () => new Promise((r) => setTimeout(r, 0));

/** A fake channel to Rust: `open` resolves when the test says, and every call is recorded. */
function fakeIpc() {
  const calls: string[] = [];
  let resolveOpen: (id: string) => void = () => {};
  let rejectOpen: (e: unknown) => void = () => {};
  let onData: (b: ArrayBuffer) => void = () => {};
  let onEnd: (e: GuacTunnelEvent) => void = () => {};
  const sends: { data: string; done: () => void }[] = [];
  const ipc: TunnelIpc = {
    open: vi.fn((size, d, e) => {
      calls.push(`open ${size.width}x${size.height}@${size.dpi}`);
      onData = d;
      onEnd = e;
      return new Promise<string>((res, rej) => {
        resolveOpen = res;
        rejectOpen = rej;
      });
    }),
    send: vi.fn(
      (id: string, data: string) =>
        new Promise<unknown>((res) => {
          calls.push(`send ${id} ${data}`);
          sends.push({ data, done: () => res(null) });
        }),
    ),
    ack: vi.fn(async (id: string, bytes: number) => void calls.push(`ack ${id} ${bytes}`)),
    close: vi.fn(async (id: string) => void calls.push(`close ${id}`)),
  };
  return {
    ipc,
    calls,
    sends,
    open: (id: string) => resolveOpen(id),
    fail: (e: unknown) => rejectOpen(e),
    data: (s: string) => onData(enc(s)),
    end: (e: GuacTunnelEvent) => onEnd(e),
  };
}

afterEach(() => vi.useRealTimers());

const SIZE = () => ({ width: 1280, height: 800, dpi: 192 });

describe("the tunnel over the app's channel", () => {
  it("opens at the tab's size, delivers instructions split anywhere, and acks each batch after parsing it", async () => {
    const f = fakeIpc();
    const t = createTunnel(f.ipc, SIZE);
    const got: string[] = [];
    t.oninstruction = (op, args) => got.push(`${op}(${args.join(",")})`);
    t.connect("");
    expect(t.state).toBe(Guacamole.Tunnel.State.CONNECTING);
    expect(f.calls).toEqual(["open 1280x800@192"]);
    f.open("s1");
    await flush();
    expect(t.state).toBe(Guacamole.Tunnel.State.OPEN);
    f.data("4.size,1.0,3.");
    f.data("640,3.480;4.sync,1.5;");
    expect(got).toEqual(["size(0,640,480)", "sync(5)"]);
    await flush();
    expect(f.calls.filter((c) => c.startsWith("ack"))).toEqual(["ack s1 13", "ack s1 21"]);
  });

  it("holds the acks of batches that arrive before the open returns", async () => {
    const f = fakeIpc();
    const t = createTunnel(f.ipc, SIZE);
    const got: string[] = [];
    t.oninstruction = (op) => got.push(op);
    t.connect("");
    f.data("4.sync,1.1;");
    expect(got).toEqual(["sync"]);
    expect(f.calls.some((c) => c.startsWith("ack"))).toBe(false);
    f.open("s1");
    await flush();
    expect(f.calls).toContain("ack s1 11");
  });

  it("keeps one send in flight and sends what queued behind it as one, in order", async () => {
    const f = fakeIpc();
    const t = createTunnel(f.ipc, SIZE);
    t.connect("");
    t.sendMessage("key", 65, 1);
    f.open("s1");
    await flush();
    expect(f.sends.map((s) => s.data)).toEqual(["3.key,2.65,1.1;"]);
    t.sendMessage("key", 65, 0);
    t.sendMessage("mouse", 1, 2, 0);
    await flush();
    expect(f.sends).toHaveLength(1);
    f.sends[0]?.done();
    await flush();
    expect(f.sends.map((s) => s.data)).toEqual(["3.key,2.65,1.1;", "3.key,2.65,1.0;5.mouse,1.1,1.2,1.0;"]);
  });

  it("splits a long queue at instruction boundaries so no send passes the cap", async () => {
    const f = fakeIpc();
    const t = createTunnel(f.ipc, SIZE);
    t.connect("");
    const big = "x".repeat(SEND_MAX / 2);
    t.sendMessage("clipboard", big);
    t.sendMessage("clipboard", big);
    f.open("s1");
    await flush();
    expect(f.sends).toHaveLength(1);
    f.sends[0]?.done();
    await flush();
    expect(f.sends).toHaveLength(2);
    for (const s of f.sends) expect(new TextEncoder().encode(s.data).length).toBeLessThanOrEqual(SEND_MAX);
  });

  it("closes a session whose open returns after the tab let go of it, and delivers nothing from it", async () => {
    const f = fakeIpc();
    const t = createTunnel(f.ipc, SIZE);
    const got: string[] = [];
    t.oninstruction = (op) => got.push(op);
    t.connect("");
    t.release();
    f.open("s1");
    await flush();
    expect(f.calls).toContain("close s1");
    f.data("4.sync,1.1;");
    expect(got).toEqual([]);
  });

  it("reports the end once, after the data, and a refused open as a failure", async () => {
    const f = fakeIpc();
    const t = createTunnel(f.ipc, SIZE);
    const ends: TunnelEnd[] = [];
    t.onend = (e) => ends.push(e);
    t.connect("");
    f.open("s1");
    await flush();
    f.end({ kind: "Ended", message: "The desktop closed the session." });
    expect(ends).toEqual([{ kind: "Ended", message: "The desktop closed the session." }]);
    expect(t.state).toBe(Guacamole.Tunnel.State.CLOSED);
    t.disconnect();
    expect(f.calls).not.toContain("close s1");

    const g = fakeIpc();
    const u = createTunnel(g.ipc, SIZE);
    const uEnds: TunnelEnd[] = [];
    u.onend = (e) => uEnds.push(e);
    u.connect("");
    g.fail({ kind: "SignInNeeded", message: "Sign in again", details: null });
    await flush();
    expect(uEnds).toEqual([
      { kind: "Failed", error: { kind: "SignInNeeded", message: "Sign in again", details: null } },
    ]);
  });

  it("after the server's goodbye, waits for Rust's end, and ends by itself if none comes", async () => {
    vi.useFakeTimers();
    const f = fakeIpc();
    const t = createTunnel(f.ipc, SIZE);
    const ends: TunnelEnd[] = [];
    t.onend = (e) => ends.push(e);
    t.connect("");
    f.open("s1");
    await vi.advanceTimersByTimeAsync(0);
    t.disconnect(); // the library, on the server's `disconnect`
    t.sendMessage("key", 1, 1);
    await vi.advanceTimersByTimeAsync(END_WAIT_MS - 1);
    expect(ends).toEqual([]);
    expect(f.calls.some((c) => c.startsWith("send"))).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    expect(ends).toEqual([{ kind: "Ended", message: "The session ended." }]);
    expect(f.calls).toContain("close s1");
  });

  it("a tab that lets go closes the session and hears no end", async () => {
    const f = fakeIpc();
    const t = createTunnel(f.ipc, SIZE);
    const ends: TunnelEnd[] = [];
    t.onend = (e) => ends.push(e);
    t.connect("");
    f.open("s1");
    await flush();
    t.release();
    expect(f.calls).toContain("close s1");
    f.end({ kind: "Closed" });
    expect(ends).toEqual([]);
  });
});
