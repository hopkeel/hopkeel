// Command-finished notices and task progress (Task 21, board M3Sessions). Fed by the terminal's OSC 133 prompt marks,
// OSC 9;4 progress, Enter and output (useTaskWatch), with an idle fallback for shells that send no marks. Memory only:
// command text is remote text, cleaned here, never saved and never put in a desktop notification.
import { create } from "zustand";
import { useUnseen } from "../../app/sessionMarks";
import { hasTab, useSessions } from "../../state/sessions";
import { activateTab, useSettings } from "../../state/tabs";
import { cleanTitle } from "../terminal/programTitle";
import { notify, useNotices } from "../notify/store";
import { focusPane } from "../panes/panes";
import { isOnScreen } from "../split/split";

/** A command counts as long from 10 s; without prompt marks it ended once output is idle for 3 s. */
export const LONG_MS = 10_000;
export const IDLE_MS = 3_000;
const COMMAND_MAX = 80;
const OSC_MAX = 1024;
const DESKTOP_GAP_MS = 60_000;
const STALE_PROGRESS_MS = 5 * 60_000;
/** When each session last raised a desktop notice (memory only; a few entries per run). */
const lastDesktop = new Map<string, number>();

/** `enter`: started by Enter, not by a C mark: the idle fallback may end it even in a marked session (after `exec`
 * into a shell without marks no A or D ever comes). */
type Run = { at: number; command: string | null; out: number; enter: boolean };
type Done = { at: number; ran: number; exit: number | null; command: string | null };
export type Task = {
  /** The shell sends OSC 133 marks: runs it starts (C) end by its marks, not by idle output. */
  marks: boolean;
  /** A full-screen program has the screen (alternate buffer): no fallback start or end. */
  alt: boolean;
  run: Run | null;
  /** OSC 9;4: 1 normal, 2 error, 3 no percent, 4 paused. */
  /** `at`: the first report; `last`: the latest (a bar that stopped moving long ago holds no run open). */
  progress: { state: 1 | 2 | 3 | 4; percent: number | null; at: number; last: number } | null;
  done: Done | null;
};
export type TaskEvent =
  | { t: "A" | "B" }
  | { t: "C"; command: string | null }
  | { t: "D"; exit: number | null }
  | { t: "enter" }
  | { t: "out" }
  | { t: "tick" }
  | { t: "alt"; on: boolean }
  | { t: "progress"; state: 0 | 1 | 2 | 3 | 4; percent: number | null }
  | { t: "end" };

const EMPTY: Task = { marks: false, alt: false, run: null, progress: null, done: null };

/** One step of a session's task: the new state, and the finished command when it ran long enough to tell. */
export function step(task: Task, ev: TaskEvent, now: number): { task: Task; finished?: Done } {
  const finish = (run: Run, exit: number | null, at = now, extra: Partial<Task> = {}) => {
    const done = { at, ran: at - run.at, exit, command: run.command };
    const long = done.ran >= LONG_MS;
    // Only a long command leaves a finished line (the card); a quick `ls` leaves none.
    return {
      task: { ...task, ...extra, run: null, progress: null, done: long ? done : null },
      ...(long ? { finished: done } : {}),
    };
  };
  switch (ev.t) {
    case "A":
      // The prompt came back: whatever ran has ended (no D: exit unknown).
      return task.run
        ? finish(task.run, null, now, { marks: true })
        : { task: task.marks ? task : { ...task, marks: true } };
    case "B":
      return { task: task.marks ? task : { ...task, marks: true } };
    case "C":
      return {
        task: { ...task, marks: true, run: { at: now, command: ev.command, out: now, enter: false }, done: null },
      };
    case "D":
      return task.run ? finish(task.run, ev.exit, now, { marks: true }) : { task: { ...task, marks: true } };
    case "enter":
      if (task.run || task.alt) return { task };
      return { task: { ...task, run: { at: now, command: null, out: now, enter: true }, done: null } };
    case "out":
      // Output arrives every frame: the time is only needed to the half second.
      if (!task.run || now - task.run.out < 500) return { task };
      return { task: { ...task, run: { ...task.run, out: now } } };
    case "tick": {
      const r = task.run;
      // A command that still reports progress is running, however quiet its output; a full bar, or one that stopped
      // moving five minutes ago, holds nothing open.
      const p = task.progress;
      const reporting = p && p.percent !== 100 && now - p.last < STALE_PROGRESS_MS;
      if (!r || !r.enter || task.alt || reporting || now - r.out < IDLE_MS) return { task };
      return r.out - r.at >= LONG_MS ? finish(r, null, r.out) : { task: { ...task, run: null } };
    }
    case "alt":
      return { task: task.alt === ev.on ? task : { ...task, alt: ev.on } };
    case "progress":
      if (ev.state === 0) return { task: task.progress ? { ...task, progress: null } : task };
      // The same report again (programs repeat it): nothing changes.
      if (task.progress?.state === ev.state && task.progress.percent === ev.percent) return { task };
      return {
        task: { ...task, progress: { state: ev.state, percent: ev.percent, at: task.progress?.at ?? now, last: now } },
      };
    case "end":
      return { task: task.run || task.progress ? { ...task, run: null, progress: null } : task };
  }
}

export const useTasks = create<{ tasks: Readonly<Record<string, Task>>; now: number }>(() => ({
  tasks: {},
  now: Date.now(),
}));

/** Feeds one event to a session's task (an unknown or ended session is ignored). */
export function feed(id: string, ev: TaskEvent) {
  const s = useSessions.getState().sessions[id];
  if (!s || s.state !== "up") return;
  const now = Date.now();
  const stored = useTasks.getState().tasks[id] ?? EMPTY;
  let was = stored;
  // A progress report held for the next frame lands before anything else of this session (so a command's end clears
  // it, never the other way round).
  const held = ev.t === "progress" ? undefined : pendingProgress.get(id);
  if (held) {
    pendingProgress.delete(id);
    was = step(was, held, now).task;
  }
  const { task, finished } = step(was, ev, now);
  if (task !== stored) useTasks.setState((st) => ({ tasks: { ...st.tasks, [id]: task }, now }));
  if (finished) announce(id, finished);
}

/** OSC 133 (A prompt, B command line, C running, D;exit finished). `C;cmdline=` / `C;cmdline_url=` carry the
 * command where the shell sends it. */
export function onOsc133(id: string, data: string): boolean {
  // A command line longer than this is cut before any decoding or cleaning (xterm allows OSC payloads of megabytes).
  const [kind, ...rest] = data.slice(0, OSC_MAX).split(";");
  if (kind === "A" || kind === "B") feed(id, { t: kind });
  else if (kind === "C") {
    const raw = rest.join(";");
    let command: string | null = null;
    if (raw.startsWith("cmdline=")) command = raw.slice(8);
    else if (raw.startsWith("cmdline_url="))
      try {
        // The cut can split a %XX escape: that tail goes.
        command = decodeURIComponent(raw.slice(12).replace(/%[0-9a-f]?$/i, ""));
      } catch {
        command = null;
      }
    feed(id, { t: "C", command: (command && cleanTitle(command, COMMAND_MAX)) || null });
  } else if (kind === "D") {
    const code = rest[0] ?? "";
    feed(id, { t: "D", exit: /^-?\d{1,6}$/.test(code) ? Number(code) : null });
  }
  return true;
}

/** OSC 9;4;state;percent (0 clears). Any other OSC 9 (a message) is left alone. */
export function onOsc9(id: string, data: string): boolean {
  const m = /^4;([0-4])(?:;(\d{1,6}))?$/.exec(data.slice(0, 16));
  if (!m) return false;
  const state = Number(m[1]) as 0 | 1 | 2 | 3 | 4; // the regex allows only 0-4
  const percent = state === 3 || m[2] === undefined ? null : Math.min(100, Number(m[2]));
  feedProgress(id, { t: "progress", state, percent });
  return true;
}

// Progress can arrive many times a frame: the first report of a frame is written at once, later ones wait for the next
// frame, where only each session's last one is written.
const pendingProgress = new Map<string, TaskEvent>();
let frameOpen = false;
let frameAsked = false;
function feedProgress(id: string, ev: TaskEvent) {
  if (!frameOpen) {
    frameOpen = true;
    feed(id, ev);
  } else pendingProgress.set(id, ev);
  if (!frameAsked) {
    frameAsked = true;
    requestAnimationFrame(flushProgress);
  }
}
/** Ends the frame: each session's waiting report is written. */
export function flushProgress() {
  frameAsked = false;
  frameOpen = false;
  const waiting = [...pendingProgress];
  pendingProgress.clear();
  for (const [id, ev] of waiting) feed(id, ev);
}
/** Enter reached the terminal; on the alternate screen it belongs to the full-screen program. */
export const userEnter = (id: string, alt: boolean) => void (alt || feed(id, { t: "enter" }));
export const sessionOutput = (id: string) => feed(id, { t: "out" });
export const setAlt = (id: string, on: boolean) => feed(id, { t: "alt", on });

/** "45 s", "18 min", "2 h 14 min". */
export function duration(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} min`;
  return `${Math.floor(m / 60)} h${m % 60 ? ` ${m % 60} min` : ""}`;
}
/** "Finished just now", "Finished 5 min ago, exit 2". */
export function finishedLine(d: Done, now: number): string {
  const m = Math.floor((now - d.at) / 60_000);
  const when = m < 1 ? "just now" : m < 60 ? `${m} min ago` : `${Math.floor(m / 60)} h ago`;
  return `Finished ${when}${d.exit === null ? "" : `, exit ${d.exit}`}`;
}

/** How the reported progress stands: OSC 9;4 state 2 is an error, 4 paused. */
export type ProgressState = "normal" | "error" | "paused";
const progressState = (s: 1 | 2 | 3 | 4 | undefined): ProgressState =>
  s === 2 ? "error" : s === 4 ? "paused" : "normal";
/** The words for a percent: "42% done", "failed at 42%", "paused at 42%". */
export const percentWords = (percent: number, state: ProgressState) =>
  state === "error" ? `failed at ${percent}%` : state === "paused" ? `paused at ${percent}%` : `${percent}% done`;

/** What a tab shows: the reported percent (and how it stands), else the time a long command has run. */
export function taskFace(
  task: Task | undefined,
  now: number,
): { percent: number | null; state: ProgressState; elapsed: string | null } {
  const percent = task?.progress?.percent ?? null;
  const since = task?.run?.at ?? task?.progress?.at;
  // In 10 s steps under a minute: a tab never counts every second (nothing moves on it).
  const ms = since === undefined ? 0 : now - since;
  const elapsed = percent === null && ms >= LONG_MS ? duration(ms < 60_000 ? ms - (ms % 10_000) : ms) : null;
  return { percent, state: progressState(task?.progress?.state), elapsed };
}
export function useTaskFace(sessionId: string) {
  const percent = useTasks((st) => taskFace(st.tasks[sessionId], st.now).percent);
  const state = useTasks((st) => taskFace(st.tasks[sessionId], st.now).state);
  const elapsed = useTasks((st) => taskFace(st.tasks[sessionId], st.now).elapsed);
  return { percent, state, elapsed };
}

/** The finished toast: the latest notice, with the tab it came from. */
export type FinishedToast = { notice: string; tab: string; pane: string; title: string; body: string; place: string };
export const useFinishedToast = create<{ toast: FinishedToast | null }>(() => ({ toast: null }));
export const TAB_CLOSED = "Tab closed";

/** Switches to the tab (and focuses its pane, also inside a split view); never changes the open vault. */
export function showTab(tab: string, pane: string) {
  const { sessions } = useSessions.getState();
  if (!hasTab(sessions, tab)) return;
  activateTab(tab);
  const id = sessions[pane]?.tab === tab ? pane : tab;
  focusPane(tab, id);
  // The panel is shown on the next frame; its terminal takes the keys then.
  requestAnimationFrame(() => focusPane(tab, id, true));
}

/** A long command ended. Out of sight: the tab's tick, and (setting on) the notice, the toast and, with the window in
 * the background, a desktop notification that names no command. */
function announce(id: string, done: Done) {
  const s = useSessions.getState().sessions[id];
  if (!s) return;
  const tab = s.tab;
  const onScreen = isOnScreen(tab);
  const away = !document.hasFocus();
  // Looking at it: the tab on screen in the window in front.
  if (onScreen && !away) return;
  // The tick waits for the tab to be shown; one on screen is shown already.
  if (!onScreen) useUnseen.setState((u) => (u.tabs.includes(tab) ? u : { tabs: [...u.tabs, tab] }));
  if (!useSettings.getState().finishedNotices) return;
  const title = `Finished on ${s.title}`;
  const tail = `ran ${duration(done.ran)}${done.exit === null ? "" : ` and exited ${done.exit}`}`;
  const body = `${done.command ?? "A command"} ${tail}`;
  // One live notice per session: a program that loops its marks can't flood the bell.
  const key = `finished:${id}`;
  const old = notify.find(key);
  if (old) notify.resolve(old);
  const notice = notify.post({
    key,
    kind: "notice",
    title,
    source: body,
    ...(s.hostId ? { hostId: s.hostId } : {}),
    link: { tab, pane: id },
    place: s.title,
    actions: [{ label: "Show", name: `Show ${s.title}`, leaves: true, run: () => showTab(tab, id) }],
  });
  useFinishedToast.setState({ toast: { notice, tab, pane: id, title, body, place: s.title } });
  // At most one desktop notice per session a minute: a host looping commands can't flood the desktop (the toast and
  // the bell entry follow every finish).
  const now = Date.now();
  if (away && now - (lastDesktop.get(id) ?? -Infinity) >= DESKTOP_GAP_MS) {
    lastDesktop.set(id, now);
    desktopNotice(title, `A command ${tail}.`, () => showTab(tab, id));
  }
}

/** A desktop notification through `Notification`, which tauri-plugin-notification provides in the app. Only once
 * permission is granted: it is asked for from a user gesture (askNoticePermission), never here. The body names no
 * command. Where the platform reports a click (the plugin's desktop notifications don't), it brings the tab back;
 * otherwise the toast and the bell entry carry Show. */
function desktopNotice(title: string, body: string, onClick: () => void) {
  if (typeof Notification === "undefined" || Notification.permission !== "granted") return;
  const n = new Notification(title, { body });
  n.onclick = () => {
    window.focus();
    onClick();
  };
}
/** Asks for desktop notification permission; call it only from a user gesture (Settings' switch turned on). */
export function askNoticePermission() {
  if (typeof Notification === "undefined" || Notification.permission !== "default") return;
  void Notification.requestPermission().catch(() => {});
}

/** While unlocked: the clock for elapsed times and the idle fallback, ended sessions' tasks, and closed tabs' notices.
 * Returns the unsubscribe. */
export function watchTasks() {
  const timer = setInterval(() => {
    const { tasks } = useTasks.getState();
    // The clock runs only while something runs or reports progress (nothing else on screen counts time).
    const ids = Object.keys(tasks).filter((id) => tasks[id]?.run || tasks[id]?.progress);
    if (!ids.length) return;
    useTasks.setState({ now: Date.now() });
    for (const id of ids) if (tasks[id]?.run) feed(id, { t: "tick" });
  }, 1000);
  const off = useSessions.subscribe((s) => {
    const { tasks } = useTasks.getState();
    const next = Object.fromEntries(
      Object.entries(tasks).flatMap(([id, t]): [string, Task][] => {
        const x = s.sessions[id];
        // An ended session's held progress goes with it; a closed one's desktop-notice time too.
        if (x?.state !== "up") pendingProgress.delete(id);
        if (!x) {
          lastDesktop.delete(id);
          return [];
        }
        return [[id, x.state === "up" ? t : step(t, { t: "end" }, Date.now()).task]];
      }),
    );
    if (
      Object.keys(next).some((id) => next[id] !== tasks[id]) ||
      Object.keys(next).length !== Object.keys(tasks).length
    )
      useTasks.setState({ tasks: next });
    // A finished notice whose tab closed loses Show and says so.
    const stale = useNotices
      .getState()
      .items.some((n) => n.key?.startsWith("finished:") && n.actions.length && !hasTab(s.sessions, n.link.tab ?? ""));
    if (stale)
      useNotices.setState((st) => ({
        items: st.items.map((n) =>
          n.key?.startsWith("finished:") && n.actions.length && !hasTab(s.sessions, n.link.tab ?? "")
            ? { ...n, actions: [], meta: [TAB_CLOSED], link: {}, place: undefined }
            : n,
        ),
      }));
  });
  return () => {
    clearInterval(timer);
    off();
  };
}
