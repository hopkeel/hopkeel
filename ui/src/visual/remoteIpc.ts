// M3b G4/G5: the mocked backend for the remote desktop scenes (visual/remote.tsx). Two servers and their connections;
// guac_open answers with real Guacamole instructions (a desktop drawn in fills, then `sync`), which the real client
// parses and draws, so the connected scenes show the display path end to end.
import { Channel } from "@tauri-apps/api/core";
import type { GuacConnection, GuacServer } from "../bindings";
import { NONE } from "./devicesIpc";

const SCENE = new URLSearchParams(location.search).get("s") ?? "";
export const REMOTE = SCENE.startsWith("rd-");
const signedOut = SCENE.startsWith("rd-folder-out") || SCENE.startsWith("rd-restored");

export const RD_SERVERS: GuacServer[] = [
  {
    id: "gs-work",
    name: "Work desktops",
    url: "https://desktops.example.com/guacamole/",
    stay_signed_in: false,
    can_stay_signed_in: true,
    share_clipboard: false,
    state: signedOut ? { kind: "SignedOut" } : { kind: "SignedIn", username: "sam.lee" },
  },
  {
    id: "gs-lab",
    name: "Lab",
    url: "https://lab.example.net/",
    stay_signed_in: false,
    can_stay_signed_in: true,
    share_clipboard: true,
    state: { kind: "SignedOut" },
  },
];
const c = (id: string, name: string, protocol: string, groups: string[] = []): GuacConnection => ({
  id,
  data_source: "postgresql",
  name,
  protocol,
  groups,
});
export const RD_CONNS: GuacConnection[] = [
  c("1", "Office desktop", "rdp"),
  c("2", "Finance workstation", "rdp"),
  c("3", "Design review PC", "rdp", ["Studio"]),
  c("4", "Render node 01", "ssh", ["Studio", "Render farm"]),
  c("5", "Render node 02", "ssh", ["Studio", "Render farm"]),
  c("6", "Reception kiosk", "vnc", ["Front desk"]),
  c("7", "Build server", "ssh", ["Engineering"]),
  c("8", "Test bench Windows 11", "rdp", ["Engineering"]),
];

const enc = new TextEncoder();
/** One Guacamole instruction: each element as length.value (lengths in code points), comma-joined, then `;`. */
const ins = (...el: (string | number)[]) => el.map((e) => `${[...String(e)].length}.${e}`).join(",") + ";";
const fill = (x: number, y: number, w: number, h: number, [r, g, b]: readonly [number, number, number]) =>
  ins("rect", 0, Math.round(x), Math.round(y), Math.round(w), Math.round(h)) + ins("cfill", 14, 0, r, g, b, 255);

/** A plain desktop at `w` × `h` device pixels: wallpaper, two windows with text lines, a taskbar. */
function desktop(w: number, h: number, dpr: number): string {
  const u = (n: number) => n * dpr;
  let s = ins("size", 0, w, h) + fill(0, 0, w, h, [34, 76, 110]) + fill(0, h * 0.55, w, h * 0.45, [28, 64, 94]);
  const win = (x: number, y: number, ww: number, wh: number, lines: number) => {
    s += fill(x + u(2), y + u(4), ww, wh, [16, 32, 48]); // a soft drop under the window
    s += fill(x, y, ww, wh, [246, 247, 249]) + fill(x, y, ww, u(34), [226, 230, 235]);
    s += fill(x + ww - u(30), y + u(11), u(12), u(12), [196, 70, 64]);
    for (let i = 0; i < lines; i++)
      s += fill(x + u(24), y + u(60) + i * u(22), (ww - u(48)) * (i % 3 === 2 ? 0.55 : 0.9), u(8), [200, 205, 212]);
  };
  win(w * 0.12, h * 0.1, w * 0.46, h * 0.5, 9);
  win(w * 0.44, h * 0.32, w * 0.4, h * 0.42, 6);
  s += fill(0, h - u(44), w, u(44), [22, 26, 31]);
  for (let i = 0; i < 6; i++)
    s += fill(u(16) + i * u(40), h - u(34), u(24), u(24), i === 1 ? [90, 160, 230] : [70, 78, 88]);
  return s + ins("sync", 1);
}

const isRecord = (a: unknown): a is Record<string, unknown> =>
  typeof a === "object" && a !== null && !Array.isArray(a) && !ArrayBuffer.isView(a) && !(a instanceof ArrayBuffer);
let next = 1;

export function remoteResult(cmd: string, args: unknown): unknown {
  if (!REMOTE) return NONE;
  const a = isRecord(args) ? args : {};
  switch (cmd) {
    case "guac_servers":
      return RD_SERVERS;
    case "guac_sign_in_method":
      return a.serverId === "gs-lab"
        ? { kind: "Password" }
        : { kind: "SingleSignOn", idp_host: "login.microsoftonline.com" };
    case "guac_connections":
      return a.serverId === "gs-work" ? RD_CONNS : [];
    case "guac_open": {
      const data = a.onData;
      const end = a.onEvent;
      const w = Number(a.width);
      const h = Number(a.height);
      const dpr = Number(a.dpi) / 96 || 1;
      // VITE_GUAC_REPLAY (a file the app-path IT saved with HOPKEEL_IT_GUAC_DUMP): a real desktop's batches instead.
      const replay: unknown = import.meta.env.VITE_GUAC_REPLAY;
      if (!SCENE.startsWith("rd-connecting") && data instanceof Channel)
        setTimeout(() => {
          if (typeof replay !== "string" || !replay) return data.onmessage(enc.encode(desktop(w, h, dpr)).buffer);
          void fetch(`/@fs${replay}`)
            .then((r) => r.arrayBuffer())
            .then((b) => data.onmessage(b));
        }, 60);
      if (SCENE.startsWith("rd-ended") && end instanceof Channel)
        // Closed, not Ended: an end after the first frame would start the tab's one automatic retry.
        setTimeout(() => end.onmessage({ kind: "Closed" }), 300);
      return `gt-${next++}`;
    }
    case "guac_send":
    case "guac_ack":
    case "guac_resize":
    case "guac_close":
    case "guac_set_server_options":
      return null;
    default:
      return NONE;
  }
}
