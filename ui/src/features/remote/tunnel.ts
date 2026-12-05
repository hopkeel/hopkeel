// A Guacamole tunnel over the app's own channel to Rust (M3b-R4): the core holds the token and the server's socket;
// this side parses instruction batches, acknowledges them, and sends the client's instructions one call at a time.
import type { GuacTunnelEvent } from "../../bindings";
import { Guacamole } from "./guacamole";

/** The display a session opens with, in device pixels, and its density (96 × the device pixel ratio). */
export type DisplaySize = { readonly width: number; readonly height: number; readonly dpi: number };

/** How the tunnel ended: Rust's end event, or the open itself was refused (an `AppError`, unchecked). */
export type TunnelEnd = GuacTunnelEvent | { kind: "Failed"; error: unknown };

/** The four calls the tunnel makes; `useRemoteSession` binds them to the commands and their channels. */
export type TunnelIpc = {
  open: (
    size: DisplaySize,
    onData: (batch: ArrayBuffer) => void,
    onEnd: (e: GuacTunnelEvent) => void,
  ) => Promise<string>;
  send: (sessionId: string, data: string) => Promise<unknown>;
  ack: (sessionId: string, bytes: number) => Promise<unknown>;
  close: (sessionId: string) => Promise<unknown>;
};

/** The most one send carries (the core refuses more: `tunnel::SEND_MAX`). */
export const SEND_MAX = 256 * 1024;

export type RemoteTunnel = Guacamole.Tunnel & {
  /** Called once when the tunnel ends, after its last instruction. */
  onend: ((e: TunnelEnd) => void) | null;
  /** The tab lets go: the session closes and no end is reported (the library's `disconnect` still waits for one). */
  release: () => void;
};

/** How long to wait for Rust's end after the server's own `error` or `disconnect`, before ending without it. */
export const END_WAIT_MS = 3000;

const utf8 = new TextEncoder();
const bytes = (s: string) => utf8.encode(s).length;

/**
 * A tunnel for one session. `connect` opens it at `size()`; instructions from the server reach `oninstruction`; the
 * client's go out through `sendMessage`, at most one send in flight so they arrive in order (a key down never
 * overtakes the key up before it). `disconnect` lets go: a session whose open returns later is closed at once.
 */
export function createTunnel(ipc: TunnelIpc, size: () => DisplaySize): RemoteTunnel {
  const t = new Guacamole.Tunnel() as RemoteTunnel; // why: the library's tunnel, given the one field this file adds
  t.onend = null;
  const decoder = new TextDecoder();
  const parser = new Guacamole.Parser();
  let id: string | null = null;
  /** The tab let go, the server said goodbye, or the tunnel ended: nothing more is delivered or sent. */
  let done = false;
  /** The end was reported (or the tab let go, so none will be). */
  let ended = false;
  let wait: ReturnType<typeof setTimeout> | undefined;
  let unacked = 0;
  let queue: string[] = [];
  let inFlight = false;

  parser.oninstruction = (op, args) => {
    if (!done) t.oninstruction?.(op, args);
  };

  const ack = (n: number) => {
    if (!id) return void (unacked += n);
    // The session may have ended already: its end event says so.
    void ipc.ack(id, n).catch(() => {});
  };

  const pump = () => {
    if (inFlight || !id || done || !queue.length) return;
    let n = 0;
    let take = 0;
    for (const m of queue) {
      const b = bytes(m);
      if (take && n + b > SEND_MAX) break;
      n += b;
      take += 1;
    }
    const data = queue.slice(0, take).join("");
    queue = queue.slice(take);
    inFlight = true;
    ipc
      .send(id, data)
      // A refused send means the session is going; its end event says how.
      .catch(() => {})
      .finally(() => {
        inFlight = false;
        pump();
      });
  };

  const end = (e: TunnelEnd) => {
    if (ended) return;
    ended = true;
    done = true;
    clearTimeout(wait);
    queue = [];
    t.setState(Guacamole.Tunnel.State.CLOSED);
    t.onend?.(e);
  };

  t.connect = () => {
    t.setState(Guacamole.Tunnel.State.CONNECTING);
    const onData = (batch: ArrayBuffer) => {
      if (done) return;
      parser.receive(decoder.decode(batch));
      ack(batch.byteLength);
    };
    ipc
      .open(size(), onData, (e) => end(e))
      .then(
        (sid) => {
          if (done) {
            // Let go before the open returned (StrictMode's second run, a closed tab): never leave it open.
            void ipc.close(sid).catch(() => {});
            return;
          }
          id = sid;
          t.setState(Guacamole.Tunnel.State.OPEN);
          if (unacked) {
            const n = unacked;
            unacked = 0;
            ack(n);
          }
          pump();
        },
        (error: unknown) => end({ kind: "Failed", error }),
      );
  };

  t.sendMessage = (...elements: unknown[]) => {
    if (done || !elements.length) return;
    queue.push(Guacamole.Parser.toInstruction(elements));
    pump();
  };

  const close = () => {
    if (id) void ipc.close(id).catch(() => {});
  };

  // The library disconnects when the server sends `error` or `disconnect`: stop sending, and let Rust's end (which
  // always follows the data, with the core's words) through. Should it never come, end without it.
  t.disconnect = () => {
    if (done) return;
    done = true;
    queue = [];
    wait = setTimeout(() => {
      close();
      end({ kind: "Ended", message: "The session ended." });
    }, END_WAIT_MS);
  };

  t.release = () => {
    clearTimeout(wait);
    if (!ended) close();
    done = true;
    ended = true;
    queue = [];
    t.setState(Guacamole.Tunnel.State.CLOSED);
  };

  return t;
}
