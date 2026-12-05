// The tunnel's four calls, bound to the remote desktop commands for one connection (the token never leaves Rust).
import { Channel } from "@tauri-apps/api/core";
import { commands, type GuacTunnelEvent } from "../../bindings";
import type { RemoteTarget } from "../../state/sessions";
import type { DisplaySize, TunnelIpc } from "./tunnel";

export function remoteIpc(t: RemoteTarget): TunnelIpc {
  return {
    open: (size, onData, onEnd) => {
      const data = new Channel<ArrayBuffer>();
      data.onmessage = onData;
      const end = new Channel<GuacTunnelEvent>();
      end.onmessage = onEnd;
      return commands.guacOpen(t.serverId, t.dataSource, t.connectionId, size.width, size.height, size.dpi, data, end);
    },
    send: (id, data) => commands.guacSend(id, data),
    ack: (id, bytes) => commands.guacAck(id, bytes),
    close: (id) => commands.guacClose(id),
  };
}

/** A box of CSS pixels as the display it opens: device pixels, and 96 dpi per device pixel ratio (crisp at 2×). */
export function deviceSize(w: number, h: number, dpr = window.devicePixelRatio || 1): DisplaySize {
  return {
    width: Math.max(1, Math.round(w * dpr)),
    height: Math.max(1, Math.round(h * dpr)),
    dpi: Math.round(96 * dpr),
  };
}
