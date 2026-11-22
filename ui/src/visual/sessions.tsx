// Task 20 (board M3Sessions): Run on connect in the host editor (inherited from prod), the ask card of a snippet with a
// blank, Save output… in the tab menu, and the Saving strip and tab tag, alone and in a split pane. The backend is
// sessionsIpc.ts's.
import { splitPane } from "../features/panes/panes";
import { useStartupAsk } from "../features/snippets/run";
import { useSessions } from "../state/sessions";
import { requestEditor, useUi } from "../state/ui";
import { SESSION_SNIPPETS } from "./sessionsIpc";

type Scene = { focus: string | null; after?: (ready: () => void) => void };

const waiting = (what: string) => void (document.documentElement.dataset.visualWaiting = what);
function when<T extends Element>(sel: string, then: (el: T) => void): void {
  const el = document.querySelector<T>(sel);
  if (el) return then(el);
  waiting(sel);
  requestAnimationFrame(() => when(sel, then));
}
const settled = (ready: () => void) => requestAnimationFrame(() => requestAnimationFrame(ready));
const PATH = "/home/you/logs/prod-db-2026-11-22.txt";

export function sessionScene(scene: string): Scene | null {
  if (!scene.startsWith("sess-")) return null;
  useUi.setState({ railOpen: false });
  const s = useSessions.getState();
  const id = s.open({ hostId: "h-prod-db" }, "prod-db");
  s.markUp(id, "b-sess");
  if (scene === "sess-run-on-connect")
    return {
      focus: id,
      after: (ready) => {
        requestEditor({ kind: "host", id: "h-prod-db", folder: [] });
        when<HTMLSelectElement>(
          '.flyover select[aria-label="Run on connect"]',
          (sel) =>
            // Into view in the flyover's scroll: the board draws the field beside Login.
            (sel.scrollIntoView({ block: "center" }), settled(ready)),
        );
      },
    };
  if (scene === "sess-ask" || scene === "sess-ask-team") {
    // sess-ask-team (owner 2026-11-22, no board frame yet): a teammate's snippet with a blank, asking once per version.
    const team = scene === "sess-ask-team";
    return {
      focus: id,
      after: (ready) => {
        // Once the terminal is mounted: its first (StrictMode) attempt's cleanup drops asks.
        const tail = SESSION_SNIPPETS[1];
        if (tail)
          useStartupAsk.setState({
            asks: {
              [id]: {
                hostId: "h-prod-db",
                backendId: "b-sess",
                run: {
                  label: tail.label,
                  body: tail.body,
                  ask: team ? { by: "Priya", version: "v1" } : null,
                },
              },
            },
          });
        when<HTMLInputElement>(".startup-ask input", (input) => {
          Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "run-0412");
          input.dispatchEvent(new Event("input", { bubbles: true }));
          settled(ready);
        });
      },
    };
  }
  if (scene === "sess-save-menu")
    return {
      focus: id,
      after: (ready) =>
        when<HTMLElement>(`[id="tab-${id}"]`, (t) => {
          const r = t.getBoundingClientRect();
          const at = { clientX: r.left + 20, clientY: r.top + r.height / 2 };
          t.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, ...at }));
          when(".tab-menu", () => settled(ready));
        }),
    };
  if (scene === "sess-saving-split") {
    // Saving inside a split pane: the strip sits over that pane's terminal only.
    const pane = splitPane(id, "row");
    if (pane) {
      useSessions.getState().markUp(pane, "b-sess-2");
      useSessions.getState().setSaving(pane, PATH);
    }
    return { focus: id, after: (ready) => when(".save-strip", () => settled(ready)) };
  }
  useSessions.getState().setSaving(id, PATH);
  return { focus: id, after: (ready) => when(".save-strip", () => settled(ready)) };
}
