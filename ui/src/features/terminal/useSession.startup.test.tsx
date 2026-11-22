import { act, render, renderHook, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode } from "react";
import { beforeEach, expect, it, vi } from "vitest";

const chans = vi.hoisted(() => [] as { onmessage: (v: unknown) => void }[]);
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (v: unknown) => void = () => {};
    constructor() {
      chans.push(this);
    }
  },
}));
type Dto = { label: string; body: string; ask: { by: string | null; version: string } | null };
const { sessionWrite, trustRunOnConnect, next, slow, run } = vi.hoisted(() => {
  const gate = { on: false, release: () => {} };
  return {
    sessionWrite: vi.fn(async (..._a: unknown[]) => {}),
    trustRunOnConnect: vi.fn(async (..._a: unknown[]) => null),
    next: { n: 0 },
    slow: gate,
    run: { dto: null as Dto | null, fail: false },
  };
});
vi.mock("../../bindings", () => ({
  commands: {
    connect: async () => `b${++next.n}`,
    sessionWrite,
    sessionAck: async () => {},
    sessionClose: async () => {},
    cancelConnect: async () => null,
    sessionResize: async () => {},
    trustRunOnConnect,
    runOnConnect: async () => {
      if (slow.on) await new Promise<void>((r) => (slow.release = r));
      if (run.fail) throw { kind: "Io", message: "history unreadable", details: null };
      return run.dto;
    },
  },
}));
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { markUserInput } from "../panes/panes";
import { useSession } from "./useSession";
import { StartupAsk } from "../snippets/StartupAsk";

const PLAIN: Dto = { label: "S", body: "echo {{x:1}}", ask: null };
const BLANK: Dto = { label: "Tail log", body: "tail {{run_name}}", ask: null };
const TEAMMATE: Dto = { label: "Load env", body: "source env\n", ask: { by: "Cara", version: "v1" } };

/** A terminal whose onData handler the test can call. */
const term = () => {
  const t = {
    cols: 80,
    rows: 24,
    reset() {},
    write: (_c: unknown, done?: () => void) => done?.(),
    data: (_d: string) => {},
    onData(f: (d: string) => void) {
      t.data = f;
      return { dispose() {} };
    },
    onBinary: () => ({ dispose() {} }),
    onResize: () => ({ dispose() {} }),
  };
  return t;
};
const tick = () => new Promise((r) => setTimeout(r, 20));
const text = (i: number) => new TextDecoder().decode(new Uint8Array(sessionWrite.mock.calls[i]?.[1] as number[]));
/** The session's pane, with its terminal's input, as Pane renders it. */
const pane = (id: string) => (
  <div data-pane={id}>
    <textarea aria-label="Terminal input" className="xterm-helper-textarea" />
    <StartupAsk sessionId={id} />
  </div>
);
/** Output on the live attempt's data channel (each attempt opens its data channel, then its event channel). */
const output = () => chans[chans.length - 2]?.onmessage(new ArrayBuffer(2));
const event = (ev: unknown) => chans[chans.length - 1]?.onmessage(ev);

beforeEach(() => {
  sessionWrite.mockClear();
  trustRunOnConnect.mockClear();
  slow.on = false;
  run.dto = PLAIN;
  run.fail = false;
  useHosts.setState({ hosts: [{ id: "h1", startup_snippet: "s1" } as never] });
});

it("startup snippet written once per connect", async () => {
  const id = useSessions.getState().open({ hostId: "h1" }, "h");
  const t = term();
  renderHook(() => useSession(id, t as never), { wrapper: StrictMode });
  await tick();
  expect(sessionWrite).not.toHaveBeenCalled();
  output();
  output();
  await tick();
  expect(sessionWrite).toHaveBeenCalledTimes(1);
  const [target] = sessionWrite.mock.calls[0] as unknown as [string];
  expect(target).toBe(useSessions.getState().sessions[id]?.backendId);
  expect(text(0)).toBe("echo 1");
  // Reconnect is a new attempt: runs again.
  useSessions.getState().reconnect(id);
  await tick();
  output();
  await tick();
  expect(sessionWrite).toHaveBeenCalledTimes(2);
});

it("a reconnect during the check writes nothing for the stale attempt", async () => {
  slow.on = true;
  const id = useSessions.getState().open({ hostId: "h1" }, "h");
  renderHook(() => useSession(id, term() as never));
  await tick();
  output();
  await tick();
  useSessions.getState().reconnect(id);
  slow.release();
  await tick();
  expect(sessionWrite).not.toHaveBeenCalled();
});

it("a check that fails runs nothing and says so", async () => {
  run.fail = true;
  const id = useSessions.getState().open({ hostId: "h1" }, "h");
  renderHook(() => useSession(id, term() as never));
  await tick();
  output();
  await tick();
  expect(sessionWrite).not.toHaveBeenCalled();
  expect(useSessions.getState().sessions[id]?.warnings).toEqual(["Run on connect didn't run: history unreadable"]);
});

it("initial input written once instead of the startup snippet, and not again on reconnect", async () => {
  const id = useSessions
    .getState()
    .open({ hostId: "h1" }, "web", undefined, { initialInput: "docker exec -it 'a1' sh\n" });
  renderHook(() => useSession(id, term() as never), { wrapper: StrictMode });
  await tick();
  expect(sessionWrite).not.toHaveBeenCalled();
  output();
  await tick();
  const sent = sessionWrite.mock.calls.map((c) => new TextDecoder().decode(new Uint8Array(c[1] as number[])));
  expect(sent).toEqual(["docker exec -it 'a1' sh\n"]);
  expect(useSessions.getState().sessions[id]?.initialInput).toBeUndefined();
  useSessions.getState().reconnect(id);
  await tick();
  output();
  await tick();
  // The reconnect is a plain attempt again: the startup snippet runs, the exec does not.
  expect(sessionWrite).toHaveBeenCalledTimes(2);
  expect(text(1)).toBe("echo 1");
});

it("a snippet with a blank asks in its pane: Run writes it once and gives the terminal focus back; Skip writes nothing", async () => {
  run.dto = BLANK;
  const id = useSessions.getState().open({ hostId: "h1" }, "h");
  renderHook(() => useSession(id, term() as never), { wrapper: StrictMode });
  const view = render(pane(id));
  await tick();
  output();
  await tick();
  expect(sessionWrite).not.toHaveBeenCalled();
  const card = await screen.findByRole("dialog", { name: "Run on connect: Tail log" });
  // The blank's label reads as words.
  await userEvent.type(within(card).getByRole("textbox", { name: "Run name" }), "run-0412");
  await userEvent.click(within(card).getByRole("button", { name: "Run" }));
  expect(sessionWrite).toHaveBeenCalledTimes(1);
  expect(text(0)).toBe("tail run-0412");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.getByRole("textbox", { name: "Terminal input" })).toHaveFocus();
  act(() => useSessions.getState().reconnect(id));
  await tick();
  output();
  await tick();
  await userEvent.click(await screen.findByRole("button", { name: "Skip" }));
  expect(sessionWrite).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.getByRole("textbox", { name: "Terminal input" })).toHaveFocus();
  view.unmount();
});

it("the ask goes when its session closes, exits or reconnects", async () => {
  run.dto = BLANK;
  const id = useSessions.getState().open({ hostId: "h1" }, "h");
  renderHook(() => useSession(id, term() as never));
  const view = render(pane(id));
  for (const end of [
    () => event({ type: "Closed", data: null }),
    () => event({ type: "Exit", data: 0 }),
    () => useSessions.getState().reconnect(id),
  ]) {
    act(() => useSessions.getState().reconnect(id));
    await tick();
    output();
    await tick();
    expect(await screen.findByRole("dialog")).toBeInTheDocument();
    act(end);
    await tick();
    expect(screen.queryByRole("dialog")).toBeNull();
  }
  view.unmount();
});

it("while the ask is open the terminal takes no typing; its own replies still go out", async () => {
  run.dto = BLANK;
  const id = useSessions.getState().open({ hostId: "h1" }, "h");
  const t = term();
  renderHook(() => useSession(id, t as never));
  const view = render(pane(id));
  await tick();
  output();
  await tick();
  const card = await screen.findByRole("dialog");
  // Swallowed keys are no mystery: the card says typing waits.
  expect(within(card).getByRole("status")).toHaveTextContent("Typing is paused until you choose Run or Skip.");
  markUserInput(id);
  t.data("half-typed");
  // The user's mark lasts until the task's microtasks run; the reply comes later.
  await Promise.resolve();
  // A cursor-position report the remote asked for.
  t.data("\u001b[1;1R");
  await tick();
  expect(sessionWrite.mock.calls.map((_, i) => text(i))).toEqual(["\u001b[1;1R"]);
  view.unmount();
});

it("a teammate's snippet asks with who set it and the full command; Always remembers this version", async () => {
  run.dto = TEAMMATE;
  const id = useSessions.getState().open({ hostId: "h1" }, "h");
  renderHook(() => useSession(id, term() as never));
  const view = render(pane(id));
  await tick();
  output();
  await tick();
  const card = await screen.findByRole("dialog", { name: "Run on connect: Load env" });
  expect(card).toHaveTextContent("Set by Cara");
  expect(within(card).getByText("source env")).toBeInTheDocument();
  expect(sessionWrite).not.toHaveBeenCalled();
  await userEvent.click(within(card).getByRole("button", { name: "Always run this version" }));
  expect(trustRunOnConnect).toHaveBeenCalledWith("h1", "v1");
  expect(text(0)).toBe("source env\n");
  view.unmount();
});

it("a snippet set by no verified member says so", async () => {
  run.dto = { ...TEAMMATE, ask: { by: null, version: "v2" } };
  const id = useSessions.getState().open({ hostId: "h1" }, "h");
  renderHook(() => useSession(id, term() as never));
  const view = render(pane(id));
  await tick();
  output();
  await tick();
  const card = await screen.findByRole("dialog");
  expect(card).toHaveTextContent("Set by someone else");
  await userEvent.click(within(card).getByRole("button", { name: "Skip" }));
  expect(sessionWrite).not.toHaveBeenCalled();
  expect(trustRunOnConnect).not.toHaveBeenCalled();
  view.unmount();
});
