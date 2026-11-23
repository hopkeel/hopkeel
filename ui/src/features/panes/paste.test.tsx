// Paste and text input in a broadcasting split tab, through TerminalView and useSession, with a stand-in xterm that
// handles its textarea's events the way xterm does. A browser runs a microtask checkpoint after each event listener
// returns; jsdom does not, so the textarea's listeners here each run one microtask later, in registration order.
import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const terms = vi.hoisted(() => [] as { modes: { bracketedPasteMode: boolean } }[]);
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    unicode = { activeVersion: "" };
    options: Record<string, unknown> = {};
    modes = { bracketedPasteMode: false };
    buffer = { active: { type: "normal" }, onBufferChange: () => ({ dispose() {} }) };
    cols = 80;
    rows = 24;
    textarea: HTMLTextAreaElement | undefined;
    private data: ((d: string) => void)[] = [];
    constructor() {
      terms.push(this);
    }
    open(el: HTMLElement) {
      const ta = document.createElement("textarea");
      ta.className = "xterm-helper-textarea";
      el.appendChild(ta);
      this.textarea = ta;
      // Typed by the event name in a browser; the stand-in's listener gets a plain Event type here.
      ta.addEventListener("input", (e) => this.emit((e as InputEvent).data ?? ""));
      ta.addEventListener("paste", (e) => this.paste((e as ClipboardEvent).clipboardData?.getData("text/plain") ?? ""));
    }
    paste(text: string) {
      this.emit(this.modes.bracketedPasteMode ? `\x1b[200~${text}\x1b[201~` : text);
    }
    emit(d: string) {
      this.data.forEach((cb) => cb(d));
    }
    onData(cb: (d: string) => void) {
      this.data.push(cb);
      return { dispose() {} };
    }
    onBinary() {
      return { dispose() {} };
    }
    onResize() {
      return { dispose() {} };
    }
    // Task 21's prompt-mark, progress and output watch (session/useTermWatch.ts).
    parser = { registerOscHandler: () => ({ dispose() {} }) };
    onWriteParsed() {
      return { dispose() {} };
    }
    onTitleChange() {
      return { dispose() {} };
    }
    attachCustomKeyEventHandler() {}
    loadAddon() {}
    refresh() {}
    reset() {}
    write(_c: unknown, done?: () => void) {
      done?.();
    }
    dispose() {}
  },
}));
vi.mock("@xterm/xterm/css/xterm.css", () => ({}));
vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    fit() {}
  },
}));
// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the view calls
vi.mock("@xterm/addon-search", () => ({ SearchAddon: class {} }));
// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the view calls
vi.mock("@xterm/addon-unicode11", () => ({ Unicode11Addon: class {} }));
// oxlint-disable-next-line typescript/no-extraneous-class -- empty stand-in for a constructor the view calls
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));
vi.mock("@xterm/addon-webgl", () => ({
  WebglAddon: class {
    onContextLoss() {}
    dispose() {}
  },
}));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (v: unknown) => void = () => {};
  },
}));
const { sessionWrite, next } = vi.hoisted(() => ({
  sessionWrite: vi.fn(async (..._a: unknown[]) => {}),
  next: { n: 0 },
}));
vi.mock("../../bindings", () => ({
  commands: {
    connect: async () => `back${++next.n}`,
    sessionWrite,
    sessionAck: async () => {},
    sessionClose: async () => {},
    cancelConnect: async () => null,
    sessionResize: async () => {},
  },
}));
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { TerminalView } from "../terminal/TerminalView";
import { splitPane, usePanes } from "./panes";

const realAdd = EventTarget.prototype.addEventListener;
beforeEach(() => {
  terms.length = 0;
  next.n = 0;
  sessionWrite.mockClear();
  useSessions.setState({ sessions: {} });
  usePanes.setState({ trees: {}, focused: {}, broadcast: {}, picking: null, route: {} });
  useUi.setState({ active: "hosts" });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  // The browser's microtask checkpoint between listeners: each textarea listener runs a microtask after the one before.
  let chain = Promise.resolve();
  vi.spyOn(EventTarget.prototype, "addEventListener").mockImplementation(function (
    this: EventTarget,
    type: string,
    fn: EventListenerOrEventListenerObject | null,
    opts?: boolean | AddEventListenerOptions,
  ) {
    if (!(this instanceof HTMLTextAreaElement) || !fn || typeof fn !== "function")
      return realAdd.call(this, type, fn, opts);
    return realAdd.call(this, type, (e: Event) => void (chain = chain.then(() => fn.call(this, e))), opts);
  });
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
const settle = () => act(() => new Promise((r) => setTimeout(r, 0)));

/** A tab of three connected panes, broadcasting to all; the second pane's program asked for bracketed paste. */
async function threePanes() {
  const a = useSessions.getState().open({ quick: "u@a" });
  const b = splitPane(a, "row");
  const c = splitPane(a, "row");
  for (const id of [a, b, c]) render(<TerminalView sessionId={id} />);
  await settle();
  await settle();
  expect(terms).toHaveLength(3);
  const [, tb] = terms;
  if (tb) tb.modes.bracketedPasteMode = true;
  act(() => usePanes.getState().setBroadcast(a, [a, b, c]));
  sessionWrite.mockClear();
  return { a, b, c, regions: screen.getAllByRole("region", { name: "Terminal" }) };
}
const sent = () => {
  const out: Record<string, string> = {};
  for (const [id, bytes] of sessionWrite.mock.calls)
    // sessionWrite's second argument is the byte array useSession sends.
    out[String(id)] = (out[String(id)] ?? "") + new TextDecoder().decode(new Uint8Array(bytes as number[]));
  return out;
};

it("a paste reaches every up target, each through its own terminal's bracketed-paste mode", async () => {
  const { regions } = await threePanes();
  const paste = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(paste, "clipboardData", { value: { getData: () => "ls -la" } });
  regions[0]?.querySelector("textarea")?.dispatchEvent(paste);
  await settle();
  expect(paste.defaultPrevented).toBe(true);
  // back2 is the bracketed one; the source (back1) and back3 are not, and back3 never sees back2's brackets.
  expect(sent()).toEqual({ back1: "ls -la", back2: "\x1b[200~ls -la\x1b[201~", back3: "ls -la" });
});

it("an input event's text (emoji picker, dictation) reaches every up target", async () => {
  const { regions } = await threePanes();
  regions[2]?.querySelector("textarea")?.dispatchEvent(new InputEvent("input", { data: "😀", bubbles: true }));
  await settle();
  expect(sent()).toEqual({ back1: "😀", back2: "😀", back3: "😀" });
});
