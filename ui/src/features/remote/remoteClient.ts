// One remote desktop session's client: the library's display, keyboard, mouse, touch, clipboard and sound, wired to
// the tunnel over the app's channel. React-free: `useRemoteSession` owns its life and mounts `stage` in the tab.
import { Guacamole } from "./guacamole";
import { createTunnel, type DisplaySize, type TunnelEnd, type TunnelIpc } from "./tunnel";

/** X11 keysyms for the Send keys menu. */
const K = {
  ctrl: 0xffe3,
  alt: 0xffe9,
  del: 0xffff,
  super: 0xffeb,
  tab: 0xff09,
  print: 0xff61,
} as const;
/** The Send keys menu's combinations, pressed in order and released in reverse. */
export const KEYS = {
  ctrlAltDel: [K.ctrl, K.alt, K.del],
  windows: [K.super],
  altTab: [K.alt, K.tab],
  printScreen: [K.print],
} as const satisfies Record<string, readonly number[]>;
export type KeyCombo = keyof typeof KEYS;

/** How long Escape is held to hand the keyboard back to the app. */
export const RELEASE_MS = 1000;

export type RemoteOpts = {
  ipc: TunnelIpc;
  /** The display to open with: the tab's size in device pixels. */
  size: () => DisplaySize;
  /** The server's "Share the clipboard with remote sessions" (off: no clipboard either way). */
  clipboard: boolean;
  /** The first frame is drawn. */
  onState: (s: "up") => void;
  onEnd: (e: TunnelEnd) => void;
  /** Escape was held: the tab should give the keyboard back to the app. */
  onRelease: () => void;
};

export type Remote = {
  /** The focusable element holding the display; keys and pointer are read from it. */
  readonly stage: HTMLElement;
  connect: () => void;
  disconnect: () => void;
  /** Scales the display to fit a box of CSS pixels (letterboxed, never scrolled). */
  fit: (width: number, height: number) => void;
  scale: () => number;
  /** The remote display's size in its own pixels (0 before the first frame). */
  displaySize: () => { width: number; height: number };
  /** Asks the desktop for a new size (device pixels): RDP's display update, SSH's terminal size. */
  resize: (width: number, height: number) => void;
  sendKeys: (combo: readonly number[]) => void;
  /** Releases every key the desktop thinks is down (focus left the display). */
  releaseKeys: () => void;
  /** Text from this device's clipboard to the desktop's (only with the clipboard shared). */
  pushClipboard: (text: string) => void;
  setMuted: (muted: boolean) => void;
  /** Wraps a sound stream so it is dropped while muted (exposed for tests). */
  muteable: (stream: { onblob: ((d: string) => void) | null }) => void;
};

export function createRemote(o: RemoteOpts): Remote {
  const tunnel = createTunnel(o.ipc, o.size);
  const client = new Guacamole.Client(tunnel);
  const display = client.getDisplay();
  const stage = document.createElement("div");
  stage.className = "rd-display";
  stage.tabIndex = 0;
  stage.append(display.getElement());
  let muted = false;
  /** The box the display last fitted (CSS pixels): a new remote size re-fits it. */
  let box = { w: 0, h: 0 };
  let held: ReturnType<typeof setTimeout> | undefined;
  let up = false;

  tunnel.onend = (e) => {
    clearTimeout(held);
    o.onEnd(e);
  };
  client.onstatechange = (s) => {
    if (s === Guacamole.Client.State.CONNECTED && !up) {
      up = true;
      o.onState("up");
    }
  };

  // Keys: the app's own shortcuts are handled in its capture-phase listeners first (preventDefault) unless this
  // stage captures the keyboard; whatever the app took never reaches the desktop. A capture listener registered before
  // the library's own (also capture) so it runs first.
  stage.addEventListener(
    "keydown",
    (e) => {
      if (e.key === "Escape" && !e.repeat) {
        clearTimeout(held);
        held = setTimeout(o.onRelease, RELEASE_MS);
      }
      if (e.defaultPrevented) e.stopImmediatePropagation();
    },
    true,
  );
  stage.addEventListener("keyup", (e) => {
    if (e.key === "Escape") clearTimeout(held);
  });
  const keyboard = new Guacamole.Keyboard(stage);
  keyboard.onkeydown = (keysym) => {
    client.sendKeyEvent(1, keysym);
    return true;
  };
  keyboard.onkeyup = (keysym) => client.sendKeyEvent(0, keysym);
  stage.addEventListener("blur", () => {
    clearTimeout(held);
    keyboard.reset();
  });

  // Pointer, wheel and touch; the desktop's own cursor is drawn by the display, so the local one is hidden (CSS).
  const el = display.getElement();
  const mouse = new Guacamole.Mouse(el);
  mouse.onEach(["mousedown", "mousemove", "mouseup"], (e) => client.sendMouseState(e.state, true));
  const touch = new Guacamole.Mouse.Touchscreen(el);
  touch.onEach(["mousedown", "mousemove", "mouseup"], (e) => client.sendMouseState(e.state, true));

  const muteable: Remote["muteable"] = (stream) => {
    const inner = stream.onblob;
    stream.onblob = (d) => {
      if (!muted) inner?.(d);
    };
  };
  client.onaudio = (stream, mimetype) => {
    const player = Guacamole.AudioPlayer.getInstance(stream, mimetype);
    if (player) muteable(stream);
    return player;
  };

  if (o.clipboard)
    client.onclipboard = (stream, mimetype) => {
      // Text only (M3b-R7); the value is never logged or kept.
      if (!mimetype.startsWith("text/")) return;
      const reader = new Guacamole.StringReader(stream);
      let text = "";
      reader.ontext = (t) => void (text += t);
      reader.onend = () => void navigator.clipboard?.writeText(text).catch(() => {});
    };

  const fitBox = () => {
    const dw = display.getWidth();
    const dh = display.getHeight();
    if (!dw || !dh || box.w <= 0 || box.h <= 0) return;
    display.scale(Math.min(box.w / dw, box.h / dh));
  };
  display.onresize = fitBox;

  const sendKeys = (combo: readonly number[]) => {
    for (const k of combo) client.sendKeyEvent(1, k);
    for (const k of [...combo].reverse()) client.sendKeyEvent(0, k);
  };

  return {
    stage,
    connect: () => client.connect(""),
    disconnect: () => {
      clearTimeout(held);
      client.disconnect();
    },
    fit: (w, h) => {
      box = { w, h };
      fitBox();
    },
    scale: () => display.getScale(),
    displaySize: () => ({ width: display.getWidth(), height: display.getHeight() }),
    resize: (w, h) => {
      if (w > 0 && h > 0) client.sendSize(Math.round(w), Math.round(h));
    },
    sendKeys,
    releaseKeys: () => keyboard.reset(),
    pushClipboard: (text) => {
      if (!o.clipboard || !text) return;
      const writer = new Guacamole.StringWriter(client.createClipboardStream("text/plain"));
      writer.sendText(text);
      writer.sendEnd();
    },
    setMuted: (m) => void (muted = m),
    muteable,
  };
}
