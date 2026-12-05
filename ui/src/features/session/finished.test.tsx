import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", async (orig) => ({
  ...(await orig<object>()),
  // Every command the shell calls resolves to an empty list.
  commands: new Proxy({}, { get: () => async () => [] }),
}));
vi.mock("../terminal/TerminalView", () => ({ TerminalView: () => <div /> }));
vi.mock("../hosts/HostsTab", () => ({ HostsTab: () => null }));
vi.mock("../hosts/Keychain", () => ({ Keychain: () => null }));
import { Shell } from "../../app/App";
import { useUnseen } from "../../app/sessionMarks";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { setSetting } from "../../state/tabs";
import { setActive, useUi } from "../../state/ui";
import { useLocalInfo } from "../local/local";
import { useNotices } from "../notify/store";
import { focusedOf, splitPane } from "../panes/panes";
import { isOnScreen, useSplit } from "../split/split";
import { flushProgress, useFinishedToast, useTasks, userEnter, onOsc133, onOsc9, sessionOutput } from "./finished";

// OSC 9;4 writes are coalesced per frame: the tests end the frame at once.
const osc9 = (id: string, data: string) => (onOsc9(id, data), flushProgress());

let a = "";
let b = "";
const T0 = new Date("2026-11-22T10:00:00Z").getTime();
const tab = (name: RegExp) => screen.getByRole("tab", { name });
const at = (ms: number) => act(() => vi.setSystemTime(T0 + ms));

beforeEach(() => {
  vi.useFakeTimers({
    shouldAdvanceTime: false,
    toFake: ["Date", "setInterval", "clearInterval", "setTimeout", "clearTimeout"],
  });
  vi.setSystemTime(T0);
  // The window is in front unless a test says otherwise (jsdom answers false).
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  useSessions.setState({ sessions: {} });
  useTasks.setState({ tasks: {} });
  useNotices.setState({ items: [] });
  useUnseen.setState({ tabs: [] });
  useFinishedToast.setState({ toast: null });
  useSplit.setState({ tree: null, picked: [] });
  setSetting({ finishedNotices: true, tabMode: "top" });
  useHosts.setState({ navVault: null });
  a = useSessions.getState().open({ quick: "me@alpha" }, "alpha");
  b = useSessions.getState().open({ quick: "me@bravo" }, "bravo");
  useSessions.getState().markUp(a, "b-a");
  useSessions.getState().markUp(b, "b-b");
  setActive(a);
  useLocalInfo.setState({ info: { os: null, shell: "/bin/sh", home: "/home/me" } as never });
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("osc_9_4_progress_on_tab", () => {
  render(<Shell />);
  act(() => osc9(b, "4;1;42"));
  expect(tab(/bravo/)).toHaveTextContent("42%");
  expect(tab(/bravo/)).toHaveAccessibleName(/, 42% done/);
  expect(tab(/bravo/).closest(".tab-wrap")).toHaveStyle({ "--p": "42%" });
  // Out-of-range percents are clamped; 9;4;0 clears it; a plain OSC 9 (a message) changes nothing.
  act(() => osc9(b, "4;1;250"));
  expect(tab(/bravo/)).toHaveTextContent("100%");
  act(() => osc9(b, "4;0"));
  expect(tab(/bravo/)).not.toHaveTextContent("%");
  act(() => osc9(b, "hello"));
  expect(tab(/bravo/)).not.toHaveTextContent("%");
  // Left bar: the second line says it, and the row fills too.
  act(() => osc9(b, "4;1;42"));
  act(() => setSetting({ tabMode: "left" }));
  expect(tab(/bravo/)).toHaveTextContent("42% done");
  // The session ending clears it.
  act(() => useSessions.getState().applyEvent(b, { type: "Closed", data: null }));
  expect(tab(/bravo/)).not.toHaveTextContent("%");
});

it("elapsed_shown_after_10s_without_progress", () => {
  render(<Shell />);
  act(() => userEnter(b, false));
  // 9 s in (the tick moves the clock a second): nothing yet; at 10 s the time shows.
  at(8_000);
  act(() => sessionOutput(b));
  act(() => vi.advanceTimersByTime(1_000));
  expect(tab(/bravo/)).not.toHaveTextContent(/\d+ s|min/);
  act(() => vi.advanceTimersByTime(1_000));
  expect(tab(/bravo/)).toHaveTextContent("10 s");
  // Output keeps coming: the command is still running at 18 minutes.
  for (let m = 1; m <= 18; m++) {
    at(m * 60_000);
    act(() => sessionOutput(b));
  }
  act(() => vi.advanceTimersByTime(1_000));
  expect(tab(/bravo/)).toHaveTextContent("18 min");
  expect(tab(/bravo/)).toHaveAccessibleName(/, running 18 min/);
});

it("finished_notice_only_when_backgrounded", () => {
  render(<Shell />);
  // A long command in the background tab: notice, toast and the tick.
  act(() => onOsc133(b, "C"));
  at(2 * 3600_000 + 14 * 60_000);
  act(() => onOsc133(b, "D;0"));
  const [n] = useNotices.getState().items;
  expect(n).toMatchObject({ kind: "notice", title: "Finished on bravo" });
  expect(n?.source).toBe("A command ran 2 h 14 min and exited 0");
  const toast = screen.getByRole("status", { name: "Finished on bravo" });
  expect(toast).toHaveTextContent("A command ran 2 h 14 min and exited 0.");
  expect(within(toast).getByRole("button", { name: "Show bravo" })).toBeInTheDocument();
  expect(useUnseen.getState().tabs).toContain(b);
  expect(tab(/bravo/)).toHaveAccessibleName(/finished, not seen/);

  // The same in the tab on screen: nothing.
  useNotices.setState({ items: [] });
  act(() => onOsc133(a, "C"));
  at(3 * 3600_000);
  act(() => onOsc133(a, "D;1"));
  expect(useNotices.getState().items).toEqual([]);
  expect(useUnseen.getState().tabs).not.toContain(a);

  // A short one in the background: nothing.
  act(() => onOsc133(b, "C"));
  at(3 * 3600_000 + 9_000);
  act(() => onOsc133(b, "D;0"));
  expect(useNotices.getState().items).toEqual([]);

  // With the setting off: no notice (the tab still gets its tick).
  act(() => setSetting({ finishedNotices: false }));
  useUnseen.setState({ tabs: [] });
  act(() => onOsc133(b, "C"));
  at(4 * 3600_000);
  act(() => onOsc133(b, "D;0"));
  expect(useNotices.getState().items).toEqual([]);
  expect(useUnseen.getState().tabs).toContain(b);
});

it("the idle fallback: no prompt marks, output idle 3 s after a command ran 10 s or more", () => {
  render(<Shell />);
  act(() => userEnter(b, false));
  at(30_000);
  act(() => sessionOutput(b));
  // The tick moves the clock on by a second too.
  at(31_000);
  act(() => vi.advanceTimersByTime(1_000));
  expect(useNotices.getState().items).toEqual([]);
  at(33_000);
  act(() => vi.advanceTimersByTime(1_000));
  expect(useNotices.getState().items[0]?.source).toBe("A command ran 30 s");
});

it("hover_card_shows_running_and_progress", () => {
  render(<Shell />);
  act(() => onOsc133(b, "C;cmdline=./sync-checkpoints.sh\x1b[31m"));
  act(() => osc9(b, "4;1;42"));
  at(12 * 60_000);
  act(() => sessionOutput(b));
  fireEvent.focus(tab(/bravo/));
  const card = screen.getByRole("group", { name: "Route" });
  expect(card).toHaveTextContent("Running ./sync-checkpoints.sh");
  expect(card).toHaveTextContent("12 min so far, 42% done");
  act(() => osc9(b, "4;0"));
  expect(screen.getByRole("group", { name: "Route" })).toHaveTextContent("No progress reported");
  // Without command text: "a command".
  act(() => onOsc133(b, "D;0"));
  act(() => onOsc133(b, "C"));
  expect(screen.getByRole("group", { name: "Route" })).toHaveTextContent("Running a command");
});

it("finished_card_shows_exit", () => {
  render(<Shell />);
  act(() => onOsc133(b, "C;cmdline=train.sh"));
  at(20_000);
  act(() => onOsc133(b, "D;2"));
  at(20_000 + 5 * 60_000);
  fireEvent.focus(tab(/bravo/));
  expect(screen.getByRole("group", { name: "Route" })).toHaveTextContent("Finished 5 min ago, exit 2");
  // An unknown exit is left out.
  act(() => onOsc133(b, "C"));
  at(20_000 + 6 * 60_000);
  act(() => onOsc133(b, "A"));
  expect(screen.getByRole("group", { name: "Route" })).toHaveTextContent(/Finished just now$/);
});

it("finished_notice_show_jumps_to_the_tab", () => {
  render(<Shell />);
  const vault = useHosts.getState().navVault;
  // A pane of a split tab: Show opens the tab and focuses that pane.
  const pane = splitPane(b, "row");
  useSessions.getState().markUp(pane, "b-b2");
  setActive(a);
  act(() => onOsc133(pane, "C"));
  at(60_000);
  act(() => onOsc133(pane, "D;0"));
  fireEvent.click(
    within(screen.getByRole("status", { name: "Finished on bravo" })).getByRole("button", { name: "Show bravo" }),
  );
  expect(useUi.getState().active).toBe(b);
  expect(focusedOf(b)).toBe(pane);
  expect(useHosts.getState().navVault).toBe(vault);

  // A tab in the split view (owner R4): Show brings the view back on screen.
  const c = useSessions.getState().open({ quick: "me@charlie" }, "charlie");
  useSplit.setState({
    tree: { kind: "row", ratio: 0.5, a: { kind: "leaf", sessionId: a }, b: { kind: "leaf", sessionId: b } } as never,
  });
  setActive(c);
  act(() => onOsc133(a, "C"));
  at(120_000);
  act(() => onOsc133(a, "D;0"));
  const n = useNotices.getState().items.find((x) => x.title === "Finished on alpha");
  act(() => n?.actions[0]?.run());
  expect(useUi.getState().active).toBe(a);
  expect(isOnScreen(b)).toBe(true);

  // The tab closed meanwhile: Show is gone and the entry says so.
  setActive(c);
  act(() => onOsc133(a, "C"));
  at(240_000);
  act(() => onOsc133(a, "D;0"));
  act(() => useSessions.getState().closeTab(a));
  const gone = useNotices.getState().items.find((x) => x.title === "Finished on alpha");
  expect(gone?.actions).toEqual([]);
  expect(gone?.meta).toEqual(["Tab closed"]);
  const toast = screen.getByRole("status", { name: "Finished on alpha" });
  expect(toast).toHaveTextContent("Tab closed");
  expect(within(toast).queryByRole("button", { name: /Show/ })).toBeNull();
});

it("Show in the bell's panel closes the panel, reads the entry and jumps to the tab", () => {
  render(<Shell />);
  act(() => onOsc133(b, "C"));
  at(60_000);
  act(() => onOsc133(b, "D;0"));
  fireEvent.click(screen.getByRole("button", { name: /^Notifications/ }));
  const panel = screen.getByRole("dialog", { name: "Notifications" });
  fireEvent.click(within(panel).getByRole("button", { name: "Show bravo" }));
  expect(screen.queryByRole("dialog", { name: "Notifications" })).toBeNull();
  expect(useUi.getState().active).toBe(b);
  expect(useNotices.getState().items[0]?.read).toBe(true);
});

it("with the window in the background: a desktop notice that names no command, and its click shows the tab", () => {
  type Made = { title: string; body: string | undefined; onclick: (() => void) | null };
  const made: Made[] = [];
  vi.stubGlobal(
    "Notification",
    class {
      static permission = "granted";
      onclick: (() => void) | null = null;
      body: string | undefined;
      title: string;
      constructor(title: string, o?: { body?: string }) {
        this.title = title;
        this.body = o?.body;
        made.push(this);
      }
    },
  );
  const focused = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  render(<Shell />);
  // The window in front: the toast and the bell only.
  act(() => onOsc133(b, "C"));
  at(60_000);
  act(() => onOsc133(b, "D;0"));
  expect(made).toEqual([]);
  focused.mockReturnValue(false);
  act(() => onOsc133(b, "C;cmdline=deploy --token=s3cret"));
  at(120_000);
  act(() => onOsc133(b, "D;0"));
  expect(made).toHaveLength(1);
  expect(made[0]).toMatchObject({ title: "Finished on bravo", body: "A command ran 1 min and exited 0." });
  expect(JSON.stringify(made)).not.toContain("s3cret");
  act(() => made[0]?.onclick?.());
  expect(useUi.getState().active).toBe(b);
  focused.mockRestore();
  vi.unstubAllGlobals();
});

it("the tab on screen with the window in the background: notice, toast and desktop notice, but no tick", () => {
  const made: string[] = [];
  vi.stubGlobal(
    "Notification",
    class {
      static permission = "granted";
      static requestPermission = vi.fn();
      constructor(title: string) {
        made.push(title);
      }
    },
  );
  const focused = vi.spyOn(document, "hasFocus").mockReturnValue(false);
  render(<Shell />);
  act(() => onOsc133(a, "C"));
  at(60_000);
  act(() => onOsc133(a, "D;0"));
  expect(useNotices.getState().items[0]?.title).toBe("Finished on alpha");
  expect(screen.getByRole("status", { name: "Finished on alpha" })).toBeInTheDocument();
  expect(made).toEqual(["Finished on alpha"]);
  expect(useUnseen.getState().tabs).not.toContain(a);
  // Looking at it (the window in front): nothing.
  useNotices.setState({ items: [] });
  focused.mockReturnValue(true);
  act(() => onOsc133(a, "C"));
  at(180_000);
  act(() => onOsc133(a, "D;0"));
  expect(useNotices.getState().items).toEqual([]);
  focused.mockRestore();
  vi.unstubAllGlobals();
});

it("never asks for notification permission on its own; turning the setting on asks", () => {
  const requestPermission = vi.fn(async () => "granted");
  const made: string[] = [];
  vi.stubGlobal(
    "Notification",
    class {
      static permission = "default";
      static requestPermission = requestPermission;
      constructor(title: string) {
        made.push(title);
      }
    },
  );
  const focused = vi.spyOn(document, "hasFocus").mockReturnValue(false);
  render(<Shell />);
  act(() => onOsc133(b, "C"));
  at(60_000);
  act(() => onOsc133(b, "D;0"));
  expect(requestPermission).not.toHaveBeenCalled();
  expect(made).toEqual([]);
  // Settings: the switch turned on asks (a user gesture).
  act(() => setSetting({ finishedNotices: false }));
  act(() => useUi.getState().openTool("tool:settings"));
  fireEvent.click(
    screen.getByRole("switch", { name: "Tell me when a long command finishes in a tab I'm not looking at" }),
  );
  expect(requestPermission).toHaveBeenCalledTimes(1);
  focused.mockRestore();
  vi.unstubAllGlobals();
});

it("left bar: hovering or focusing a row opens the same card; the collapsed bar keeps its tooltip", () => {
  setSetting({ tabMode: "left", barCollapsed: false });
  render(<Shell />);
  act(() => onOsc133(b, "C;cmdline=train.sh"));
  at(18 * 60_000);
  act(() => sessionOutput(b));
  fireEvent.focus(tab(/bravo/));
  const card = screen.getByRole("group", { name: "Route" });
  expect(card).toHaveTextContent("Running train.sh");
  expect(card).toHaveTextContent("18 min so far");
  expect(tab(/bravo/)).toHaveAttribute("aria-describedby", `${card.id}-text`);
  fireEvent.blur(tab(/bravo/));
  expect(screen.queryByRole("group", { name: "Route" })).toBeNull();
  fireEvent.mouseEnter(tab(/bravo/));
  expect(screen.getByRole("group", { name: "Route" })).toHaveTextContent("No progress reported");
  fireEvent.mouseLeave(tab(/bravo/));
  act(() => setSetting({ barCollapsed: true }));
  fireEvent.focus(tab(/bravo/));
  expect(screen.queryByRole("group", { name: "Route" })).toBeNull();
  expect(tab(/bravo/)).toHaveAttribute("title", expect.stringMatching(/running 18 min/));
  setSetting({ barCollapsed: false });
});

it("error and paused progress read differently from normal progress, on the tab, the row and the card", () => {
  render(<Shell />);
  act(() => osc9(b, "4;2;42"));
  expect(tab(/bravo/)).toHaveTextContent("42% failed");
  expect(tab(/bravo/)).toHaveAccessibleName(/, failed at 42%/);
  expect(tab(/bravo/).closest(".tab-wrap")).toHaveAttribute("data-prog", "error");
  act(() => osc9(b, "4;4;42"));
  expect(tab(/bravo/)).toHaveTextContent("42% paused");
  expect(tab(/bravo/).closest(".tab-wrap")).toHaveAttribute("data-prog", "paused");
  fireEvent.focus(tab(/bravo/));
  expect(screen.getByRole("group", { name: "Route" })).toHaveTextContent("so far, paused at 42%");
  act(() => setSetting({ tabMode: "left" }));
  expect(tab(/bravo/)).toHaveTextContent("paused at 42%");
});

it("the idle fallback leaves a command that still reports progress, and ends an Enter run after the shell lost its marks", () => {
  render(<Shell />);
  // Progress keeps a run going though output is idle.
  act(() => userEnter(b, false));
  act(() => osc9(b, "4;1;10"));
  at(60_000);
  act(() => vi.advanceTimersByTime(1_000));
  expect(useTasks.getState().tasks[b]?.run).not.toBeNull();
  act(() => osc9(b, "4;0"));
  act(() => sessionOutput(b));
  at(64_000);
  act(() => vi.advanceTimersByTime(1_000));
  expect(useNotices.getState().items[0]?.source).toMatch(/^A command ran 1 min/);
  // A marked shell, then `exec` into one without marks: a run started by Enter ends when output goes idle.
  useNotices.setState({ items: [] });
  act(() => onOsc133(b, "A"));
  act(() => userEnter(b, false));
  at(100_000);
  act(() => sessionOutput(b));
  at(104_000);
  act(() => vi.advanceTimersByTime(1_000));
  expect(useTasks.getState().tasks[b]?.run).toBeNull();
  expect(useNotices.getState().items).toHaveLength(1);
});

it("quiet store: an unchanged report writes nothing, the clock only ticks while something runs, short commands leave no finished line", () => {
  render(<Shell />);
  act(() => osc9(b, "4;1;42"));
  const before = useTasks.getState();
  act(() => osc9(b, "4;1;42"));
  expect(useTasks.getState()).toBe(before);
  act(() => osc9(b, "4;0"));
  // A short command in a marked shell: no "Finished" line in the card, and no ticking afterwards.
  act(() => onOsc133(b, "C"));
  at(2_000);
  act(() => onOsc133(b, "D;0"));
  expect(useTasks.getState().tasks[b]?.done).toBeNull();
  const idle = useTasks.getState();
  act(() => vi.advanceTimersByTime(3_000));
  expect(useTasks.getState()).toBe(idle);
});

it("the toast's Show reads the bell entry too", () => {
  render(<Shell />);
  act(() => onOsc133(b, "C"));
  at(60_000);
  act(() => onOsc133(b, "D;0"));
  fireEvent.click(
    within(screen.getByRole("status", { name: "Finished on bravo" })).getByRole("button", { name: "Show bravo" }),
  );
  expect(useNotices.getState().items[0]?.read).toBe(true);
});

it("desktop notices: at most one per session per minute; the toast and bell still follow every finish", () => {
  const made: string[] = [];
  vi.stubGlobal(
    "Notification",
    class {
      static permission = "granted";
      constructor(title: string, o?: { body?: string }) {
        made.push(`${title}: ${o?.body ?? ""}`);
      }
    },
  );
  vi.mocked(document.hasFocus).mockReturnValue(false);
  render(<Shell />);
  // A host looping a 15 s command: four finishes in a minute.
  for (let i = 1; i <= 4; i++) {
    act(() => onOsc133(b, "C"));
    at(i * 15_000);
    act(() => onOsc133(b, `D;${i}`));
  }
  expect(made).toEqual(["Finished on bravo: A command ran 15 s and exited 1."]);
  expect(useNotices.getState().items[0]?.source).toMatch(/exited 4$/);
  expect(useFinishedToast.getState().toast?.body).toMatch(/exited 4$/);
  // A minute after the last one: the next finish notifies again; another session is counted on its own.
  act(() => onOsc133(b, "C"));
  at(75_000);
  act(() => onOsc133(b, "D;5"));
  act(() => onOsc133(a, "C"));
  at(90_000);
  act(() => onOsc133(a, "D;0"));
  expect(made).toHaveLength(3);
  vi.unstubAllGlobals();
});

it("a stream of changing OSC 9;4 reports writes the store at most once per frame", () => {
  render(<Shell />);
  let writes = 0;
  const off = useTasks.subscribe(() => void writes++);
  act(() => {
    for (let i = 0; i < 100; i++) onOsc9(b, `4;1;${(i % 2) + 1}`);
  });
  expect(writes).toBeLessThanOrEqual(1);
  act(() => flushProgress());
  expect(writes).toBeLessThanOrEqual(2);
  // The last report wins.
  expect(useTasks.getState().tasks[b]?.progress?.percent).toBe(2);
  off();
});

it("a held progress report never outlives the command: it lands before the end, which then clears it", () => {
  render(<Shell />);
  // A marked shell: the program reports 99 then 100 and exits without 9;4;0; the shell sends D, all in one write.
  act(() => {
    onOsc133(b, "C");
    onOsc9(b, "4;1;99");
    onOsc9(b, "4;1;100");
    at(20_000);
    onOsc133(b, "D;0");
  });
  act(() => flushProgress());
  expect(useTasks.getState().tasks[b]?.progress).toBeNull();
  expect(useTasks.getState().tasks[b]?.run).toBeNull();
  expect(tab(/bravo/)).not.toHaveTextContent("%");
  // A shell without marks: the run started by Enter still ends by the idle fallback once output stops.
  act(() => {
    userEnter(a, false);
    onOsc9(a, "4;1;99");
    onOsc9(a, "4;1;100");
  });
  at(40_000);
  act(() => sessionOutput(a));
  act(() => flushProgress());
  at(44_000);
  act(() => vi.advanceTimersByTime(1_000));
  expect(useTasks.getState().tasks[a]?.run).toBeNull();
  expect(useTasks.getState().tasks[a]?.progress).toBeNull();
  expect(tab(/alpha/)).not.toHaveTextContent("%");
});

it("the left row's card stays inside the window: near the bottom it opens upwards", () => {
  setSetting({ tabMode: "left", barCollapsed: false });
  render(<Shell />);
  act(() => onOsc133(b, "C"));
  const row = tab(/bravo/);
  vi.spyOn(row, "getBoundingClientRect").mockReturnValue({
    top: window.innerHeight - 30,
    bottom: window.innerHeight - 4,
    left: 0,
    right: 300,
    width: 300,
    height: 26,
    x: 0,
    y: window.innerHeight - 30,
    toJSON: () => ({}),
  });
  const height = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(120);
  fireEvent.focus(row);
  const card = screen.getByRole("group", { name: "Route" });
  expect(parseInt(card.style.top, 10)).toBeLessThanOrEqual(window.innerHeight - 120 - 8);
  height.mockRestore();
});
