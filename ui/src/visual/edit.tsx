// Edit everywhere (owner, 2026-12-05): the tab menu's edit group on top and in the left bar, and the route card with a
// pencil focused from the keyboard. The backend is editIpc.ts's.
import { setSetting } from "../state/tabs";
import { useSessions } from "../state/sessions";
import { useUi } from "../state/ui";

type Scene = { focus: string | null; after?: (ready: () => void) => void };

const waiting = (what: string) => void (document.documentElement.dataset.visualWaiting = what);
function when<T extends Element>(sel: string, then: (el: T) => void): void {
  const el = document.querySelector<T>(sel);
  if (el) return then(el);
  waiting(sel);
  requestAnimationFrame(() => when(sel, then));
}
const settled = (ready: () => void) => requestAnimationFrame(() => requestAnimationFrame(ready));

export function editScene(scene: string): Scene | null {
  if (!scene.startsWith("edit-")) return null;
  useUi.setState({ railOpen: false });
  setSetting({ tabMode: scene.endsWith("-left") ? "left" : "top", barCollapsed: false, expandOnHover: false });
  const s = useSessions.getState();
  const id = s.open({ hostId: "h-prod-db" }, "prod-db");
  ["bastion-eu", "db-jump", "prod-db"].forEach((label, hop_index) =>
    s.applyEvent(id, { type: "Progress", data: { hop_index, label, state: { type: "Up" } } }),
  );
  s.markUp(id, "b-edit");
  const other = s.open({ hostId: "h-staging" }, "staging-web");
  s.markUp(other, "b-edit-2");
  // Wait for the host list: the edit items show only for a host that exists in a vault this device may edit.
  const tab = `[id="tab-${id}"]`;
  if (scene === "edit-route")
    return {
      focus: id,
      after: (ready) =>
        when<HTMLElement>(tab, (t) => {
          // ArrowDown from the tab, as a person would; until the host list loads the card has no pencil to enter.
          const press = (): void => {
            // activeElement, not :focus: a headless page without window focus never matches :focus.
            if (document.activeElement?.matches(".route-card .route-edit")) {
              settled(ready);
              return;
            }
            waiting("a focused pencil in the route card");
            t.focus();
            t.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
            requestAnimationFrame(press);
          };
          press();
        }),
    };
  return {
    focus: id,
    after: (ready) =>
      when<HTMLElement>(tab, (t) => {
        const r = t.getBoundingClientRect();
        const at = { clientX: r.left + 20, clientY: r.top + r.height / 2 };
        t.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, ...at }));
        when(".tab-menu", () => settled(ready));
      }),
  };
}
