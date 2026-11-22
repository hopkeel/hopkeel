// Task 21 (board M3Sessions): highlights in the terminal, Settings › Highlighting, a long command finished in another
// tab (tick, toast), progress on the tab (percent fill, elapsed time) and the busy tab's hover card; tabs on top, or
// on the left ("-left").
import { useUnseen } from "../app/sessionMarks";
import { notify } from "../features/notify/store";
import { useFinishedToast, useTasks, type Task } from "../features/session/finished";
import { useHighlights } from "../features/session/highlight";
import { useSplit } from "../features/split/split";
import { useSessions } from "../state/sessions";
import { useSettings } from "../state/tabs";
import { useUi } from "../state/ui";

type Scene = { focus: string | null; after?: (ready: () => void) => void };

/** The terminal text the highlights scene's session prints (visual/ipc.ts sends it). */
export const TASK_SCREEN = [
  "root@gpu-atl1:~# tail -f /var/log/train/run-0412.log",
  "step 18420  loss 1.9132  lr 2.4e-4  tok/s 41.2k",
  "WARN  rank 3: NCCL timeout 30s, retrying",
  "step 18440  loss 1.9087  lr 2.4e-4  tok/s 41.6k",
  "ERROR rank 5: out of memory (HIP error 2)",
  "step 18460  loss 1.9041  lr 2.4e-4  tok/s 41.4k",
  "",
].join("\r\n");
/** task-osc: a command starts (OSC 133 C) and reports 42% (OSC 9;4), the log prints, then the screen is cleared. */
export const TASK_OSC_SCREEN = `\x1b]133;C;cmdline=train.sh\x07\x1b]9;4;1;42\x07${TASK_SCREEN}\x1b[H\x1b[2Jroot@gpu-atl1:~# `;

function when<T extends Element>(sel: string, then: (el: T) => void): void {
  const el = document.querySelector<T>(sel);
  if (el) return then(el);
  document.documentElement.dataset.visualWaiting = sel;
  requestAnimationFrame(() => when(sel, then));
}
const settled = (ready: () => void) => requestAnimationFrame(() => requestAnimationFrame(ready));
const MIN = 60_000;
const running = (command: string | null, ago: number, percent: number | null, state: 1 | 2 | 4 = 1): Task => ({
  marks: true,
  alt: false,
  run: { at: Date.now() - ago, command, out: Date.now(), enter: false },
  progress: percent === null ? null : { state, percent, at: Date.now() - ago, last: Date.now() },
  done: null,
});

export function taskScene(scene: string): Scene | null {
  if (!scene.startsWith("task-")) return null;
  const left = scene.endsWith("-left");
  useSettings.setState({ tabMode: left ? "left" : "top", barWidth: 300, barCollapsed: false, groupByVault: false });
  useUi.setState({ railOpen: false });
  useHighlights.setState({
    rules: [
      { id: "h1", pattern: "ERROR", colour: "red", enabled: true },
      { id: "h2", pattern: "WARN", colour: "amber", enabled: true },
      { id: "h3", pattern: "loss", colour: "teal", enabled: true },
      { id: "h4", pattern: "/rank \\d+/", colour: "violet", enabled: false, off: "slow" },
    ],
  });
  const s = useSessions.getState();
  const local = s.open({ quick: "you@workstation" }, "workstation");
  const atl = s.open({ quick: "root@gpu-atl1" }, "gpu-atl1");
  const nyc = s.open({ quick: "root@gpu-nyc2" }, "gpu-nyc2");
  for (const [id, b] of [
    [local, "b-local"],
    [atl, "b-atl"],
    [nyc, "b-nyc"],
  ] as const)
    s.markUp(id, b);
  // Once the output is parsed: its marks are drawn.
  if (scene === "task-highlights")
    return { focus: atl, after: (ready) => when(".xterm-decoration", () => settled(ready)) };
  // The real path: OSC 133 and 9;4 arrive as escape sequences through xterm (no store seeding), then the screen is
  // cleared, which must leave no highlight behind.
  if (scene === "task-osc") return { focus: atl, after: (ready) => when("[data-prog]", () => settled(ready)) };
  if (scene === "task-settings")
    return {
      focus: atl,
      after: (ready) => {
        useUi.getState().openTool("tool:settings");
        when<HTMLElement>(
          ".hl-list",
          (el) => ((el.parentElement ?? el).scrollIntoView({ block: "start" }), settled(ready)),
        );
      },
    };
  // task-progress-split[-left]: workstation and gpu-atl1 share the screen (lit), workstation's fill shows over the lit
  // colour; gpu-nyc2 reports an error at 63%.
  const split = scene.startsWith("task-progress-split");
  if (split)
    useSplit.setState({
      tree: {
        kind: "split",
        dir: "row",
        ratio: 0.5,
        a: { kind: "leaf", sessionId: local },
        b: { kind: "leaf", sessionId: atl },
      },
    });
  useTasks.setState({
    tasks: {
      [local]: running("./sync-checkpoints.sh", 12 * MIN, 42),
      ...(scene.startsWith("task-finished")
        ? {}
        : { [nyc]: split ? running("train.sh", 18 * MIN, 63, 2) : running("train.sh", 18 * MIN, null) }),
    },
    now: Date.now(),
  });
  if (scene.startsWith("task-finished")) {
    useUnseen.setState({ tabs: [nyc] });
    const notice = notify.post({
      key: `finished:${nyc}`,
      kind: "notice",
      title: "Finished on gpu-nyc2",
      source: "train.sh ran 2 h 14 min and exited 0",
      link: { tab: nyc, pane: nyc },
      place: "gpu-nyc2",
      actions: [{ label: "Show", name: "Show gpu-nyc2", run: () => {} }],
    });
    useFinishedToast.setState({
      toast: {
        notice,
        tab: nyc,
        pane: nyc,
        title: "Finished on gpu-nyc2",
        body: "train.sh ran 2 h 14 min and exited 0",
        place: "gpu-nyc2",
      },
    });
    return { focus: atl, after: (ready) => when(".fin-toast", () => settled(ready)) };
  }
  // task-hover / task-hover-elapsed: the runner rests a real pointer on the busy tab (visual-check.ts).
  return { focus: atl, after: (ready) => when("[data-prog]", () => settled(ready)) };
}
