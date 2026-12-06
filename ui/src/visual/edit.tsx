// Edit everywhere (owner, 2026-12-05): the tab menu's edit group on top and in the left bar, and the route card with a
// pencil focused from the keyboard. The backend is editIpc.ts's.
import { setSetting } from "../state/tabs";
import { useHosts } from "../state/hosts";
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
  // The host's details in the rail (Host and Route cards), held in :hover by the runner so their pencils show.
  useUi.setState({ railOpen: scene.startsWith("edit-rail") });
  setSetting({ tabMode: scene.endsWith("-left") ? "left" : "top", barCollapsed: false, expandOnHover: false });
  const s = useSessions.getState();
  const id = s.open({ hostId: "h-prod-db" }, "prod-db");
  // Connecting, through the first jump host: the route hasn't reached prod-db, whose pencil sits on the status line.
  const hops = scene === "edit-route-connecting" ? ["bastion-eu"] : ["bastion-eu", "db-jump", "prod-db"];
  hops.forEach((label, hop_index) =>
    s.applyEvent(id, {
      type: "Progress",
      data: { hop_index, label, state: { type: scene === "edit-route-connecting" ? "Connecting" : "Up" } },
    }),
  );
  if (scene !== "edit-route-connecting") s.markUp(id, "b-edit");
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
  // Until the host list loads there is no pencil to show.
  if (scene.startsWith("edit-rail")) return { focus: id, after: (ready) => when(".rcard-edit", () => settled(ready)) };
  if (scene === "edit-route-connecting") {
    // The runner's pointer opens the card after this is ready, so wait for the host list instead of the card.
    const loaded = (ready: () => void): void => {
      if (useHosts.getState().hosts.some((h) => h.id === "h-prod-db")) return void settled(ready);
      waiting("the host list");
      requestAnimationFrame(() => loaded(ready));
    };
    return { focus: id, after: loaded };
  }
  // A right-click on tab `t`, as a person would.
  const rightClick = (t: HTMLElement) => {
    const r = t.getBoundingClientRect();
    const at = { clientX: r.left + 20, clientY: r.top + r.height / 2 };
    t.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, ...at }));
  };
  // The menu of the tab that isn't active (staging-web), right-clicked while prod-db's menu is open: it opens there.
  if (scene === "edit-tab-menu-inactive")
    return {
      focus: id,
      after: (ready) =>
        when<HTMLElement>(tab, (t) => {
          rightClick(t);
          when(".tab-menu", () =>
            when<HTMLElement>(`[id="tab-${other}"]`, (o) => {
              rightClick(o);
              settled(ready);
            }),
          );
        }),
    };
  return {
    focus: id,
    after: (ready) =>
      when<HTMLElement>(tab, (t) => {
        rightClick(t);
        when(".tab-menu", () => settled(ready));
      }),
  };
}
