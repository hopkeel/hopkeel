// M3b G4/G5: the mocked backend for the remote desktop scenes (visual/remote.tsx). Two servers and their connections;
// guac_open answers with real Guacamole instructions (a desktop drawn in fills, then `sync`), which the real client
// parses and draws, so the connected scenes show the display path end to end.
import { Channel } from "@tauri-apps/api/core";
import type { GuacConnection, GuacServer } from "../bindings";
import { NONE } from "./devicesIpc";

const SCENE = new URLSearchParams(location.search).get("s") ?? "";
export const REMOTE = SCENE.startsWith("rd-");
const signedOut = SCENE.startsWith("rd-folder-out") || SCENE.startsWith("rd-restored");
const signingIn = SCENE.startsWith("rd-sso");
/** A scene's base name, without "-left". */
const BASE = SCENE.replace(/-left$/, "");

export const RD_SERVERS: GuacServer[] = [
  {
    id: "gs-work",
    name: "Work desktops",
    url: "https://desktops.example.com/guacamole/",
    stay_signed_in: false,
    can_stay_signed_in: true,
    // G7: the clipboard panel's scene shares both ways.
    clipboard: SCENE.startsWith("rd-clip") ? "Both" : "Off",
    state: signedOut
      ? { kind: "SignedOut" }
      : signingIn
        ? { kind: "SigningIn" }
        : { kind: "SignedIn", username: "sam.lee" },
  },
  {
    id: "gs-lab",
    name: "Lab",
    url: "https://lab.example.net/",
    stay_signed_in: false,
    can_stay_signed_in: true,
    clipboard: "Both",
    state: { kind: "SignedOut" },
  },
];
const c = (
  id: string,
  name: string,
  protocol: string,
  groups: string[] = [],
  more: Partial<GuacConnection> = {},
): GuacConnection => ({
  id,
  data_source: "postgresql",
  name,
  protocol,
  groups,
  active: 0,
  shared_views: [],
  pool: null,
  ...more,
});
// Groups (nested), a pool, a shared view under its connection and SSH beside the desktops (board GuacHosts).
export const RD_CONNS: GuacConnection[] = [
  c("1", "Office desktop", "rdp", [], { active: 1, shared_views: ["Watch only"] }),
  c("2", "Finance workstation", "rdp"),
  c("9", "Training PCs", "rdp", [], { pool: 4, active: 3 }),
  c("10", "Jump host", "ssh"),
  c("3", "Design review PC", "rdp", ["Studio"]),
  c("4", "Render node 01", "ssh", ["Studio", "Render farm"]),
  c("5", "Render node 02", "ssh", ["Studio", "Render farm"]),
  c("6", "Reception kiosk", "vnc", ["Front desk"]),
  c("7", "Build server", "ssh", ["Engineering"]),
  c("8", "Test bench Windows 11", "rdp", ["Engineering"]),
  // The pool's members: the server lists them in a group of its name, and each opens on its own.
  ...[1, 2, 3, 4].map((n) => c(`2${n}`, `Training PC ${n}`, "rdp", ["Training PCs"], { active: n < 4 ? 1 : 0 })),
];

/** The server the add-server scenes add (board GuacSignIn). */
const NEW_SERVER: GuacServer = {
  id: "gs-new",
  name: "desk.example.org",
  url: "https://desk.example.org/guacamole/",
  stay_signed_in: false,
  can_stay_signed_in: true,
  clipboard: "Both",
  state: { kind: "SignedOut" },
};
const USER_PASS = [
  { name: "username", kind: { kind: "Username" } },
  { name: "password", kind: { kind: "Password" } },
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
  // The clipboard panel's scene: the desktop copied a path.
  if (BASE === "rd-clip")
    s += ins("clipboard", 0, "text/plain") + ins("blob", 0, btoa("build\\artifacts\\release-2611.zip")) + ins("end", 0);
  return s + ins("sync", 1);
}

const isRecord = (a: unknown): a is Record<string, unknown> =>
  typeof a === "object" && a !== null && !Array.isArray(a) && !ArrayBuffer.isView(a) && !(a instanceof ArrayBuffer);
let next = 1;

export function remoteResult(cmd: string, args: unknown): unknown {
  // Every other scene runs on a device with no remote desktop servers (the default would answer null).
  if (!REMOTE) return cmd === "guac_servers" ? [] : NONE;
  const a = isRecord(args) ? args : {};
  switch (cmd) {
    case "guac_servers":
      if (BASE === "rd-list-failed")
        return Promise.reject({ kind: "Storage", message: "Couldn't read the server list.", details: null });
      return RD_SERVERS;
    case "guac_add_server":
      return { server: NEW_SERVER, added: true };
    case "guac_sign_in_method":
      return a.serverId === "gs-lab" || (a.serverId === "gs-new" && BASE !== "rd-add-sso")
        ? { kind: "Password" }
        : { kind: "SingleSignOn", idp_host: "login.microsoftonline.com" };
    case "guac_sign_in":
      // The new server asks for a user name and password, then for the one-time code.
      if (a.serverId !== "gs-new") return NONE;
      return Array.isArray(a.answers) && a.answers.length
        ? { kind: "Needs", fields: [{ name: "guac-totp", kind: { kind: "Code" } }] }
        : { kind: "Needs", fields: USER_PASS };
    case "guac_connections":
      if (BASE === "rd-folder-error")
        return Promise.reject({ kind: "Network", message: "Couldn't reach desktops.example.com.", details: null });
      return a.serverId === "gs-work" ? RD_CONNS : [];
    case "guac_open": {
      const data = a.onData;
      const end = a.onEvent;
      const w = Number(a.width);
      const h = Number(a.height);
      const dpr = Number(a.dpi) / 96 || 1;
      // VITE_GUAC_REPLAY (a file the app-path IT saved with HOPKEEL_IT_GUAC_DUMP): a real desktop's batches instead.
      const replay: unknown = import.meta.env.VITE_GUAC_REPLAY;
      const n = next++;
      // The reconnecting scene's retry never comes up; the connecting scene's open never draws.
      const draws = BASE !== "rd-connecting" && BASE !== "rd-credentials" && !(BASE === "rd-reconnecting" && n > 1);
      // A VNC desktop keeps its own size (1024 × 768 here): the tab letterboxes it.
      const [dw, dh] = BASE === "rd-vnc" ? [1024, 768] : [w, h];
      if (draws && data instanceof Channel)
        setTimeout(() => {
          if (typeof replay !== "string" || !replay) return data.onmessage(enc.encode(desktop(dw, dh, dpr)).buffer);
          void fetch(`/@fs${replay}`)
            .then((r) => r.arrayBuffer())
            .then((b) => data.onmessage(b));
        }, 60);
      if (end instanceof Channel && data instanceof Channel)
        setTimeout(() => {
          // As the core sends an end: the server's own instruction in the last batch, then the end in plain words.
          if (BASE === "rd-ended") {
            data.onmessage(enc.encode(ins("error", "Opened elsewhere", 0x0209)).buffer);
            end.onmessage({
              kind: "Ended",
              message: "The desktop closed the session because it was opened somewhere else.",
            });
          } else if (BASE === "rd-reconnecting" && n === 1)
            end.onmessage({ kind: "Dropped", message: "Couldn't reach desktops.example.com." });
          // A connection saved without a user name and password: the desktop asks for them in the handshake.
          else if (BASE === "rd-credentials")
            data.onmessage(enc.encode(ins("required", "username", "password")).buffer);
          else if (BASE === "rd-expired") {
            data.onmessage(enc.encode(ins("error", "Session expired", 0x0301)).buffer);
            end.onmessage({ kind: "SignInNeeded" });
          }
        }, 300);
      return `gt-${n}`;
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
