// 0.2 T9b (boards UpdateReady, WhatsNew): the update card at the bottom right, its install steps, Settings › About with
// an update waiting or nothing new, and What's new on the first launch after an update and reopened from About.
// check_update answers in visual/ipc.ts (updateResult).
import type { UpdateCheck } from "../bindings";
import { useUpdates } from "../features/updates/updates";
import { LAST_KEY } from "../features/updates/whatsNewState";
import { useSessions } from "../state/sessions";
import { useSettings } from "../state/tabs";
import { useEdits } from "../features/files/useEdits";
import { useUi } from "../state/ui";

type Scene = { focus: string | null; after?: (ready: () => void) => void };

const SCENE = new URLSearchParams(location.search).get("s") ?? "";

/** The board's sample notes, as the release workflow writes them into latest.json. */
const NOTES = `### Fixed

- **Pairing files open on Windows.** A file saved on another computer was refused as expired when the clocks differed
  by a few minutes.
- **The sync footer says when a team vault is read-only,** with what to do, as the Vault page does.`;

/** What check_update answers in this scene: an update for the update scenes, nothing new for -newest, and the
 * placeholder build's answer everywhere else (no card, no check). */
export function updateResult(): UpdateCheck {
  if (SCENE === "update-about-newest") return { kind: "UpToDate" };
  if (SCENE.startsWith("update-")) return { kind: "Ready", version: "0.2.0", notes: NOTES };
  return {
    kind: "NotSetUp",
    message:
      "This build of Hopkeel can't install updates: it has no update signing key. Get new versions from the releases page.",
  };
}

function when(sel: string, then: (el: HTMLElement) => void, pick: (el: HTMLElement) => boolean = () => true): void {
  const el = [...document.querySelectorAll<HTMLElement>(sel)].find(pick);
  if (el) return then(el);
  document.documentElement.dataset.visualWaiting = sel;
  requestAnimationFrame(() => when(sel, then, pick));
}
const settled = (ready: () => void) => requestAnimationFrame(() => requestAnimationFrame(ready));

/** Once the launch check has answered. */
function answered(then: () => void): void {
  if (useUpdates.getState().found) return then();
  document.documentElement.dataset.visualWaiting = "check_update";
  requestAnimationFrame(() => answered(then));
}

/** Settings › About, opened the way a person does. */
function about(then: () => void) {
  useUi.getState().openTool("tool:settings");
  when(
    ".set-nav-item",
    (b) => (b.click(), when(".upd-about", then)),
    (b) => b.textContent === "About",
  );
}

export function updateScene(scene: string): Scene | null {
  // Every scene has run this version already: What's new opens only where a scene asks for it.
  localStorage.setItem(LAST_KEY, scene === "whats-new" ? "0.1.0" : APP_VERSION);
  localStorage.removeItem("hopkeel.updateLater");
  // update-ready keeps Restore open tabs on (the card says tabs reconnect); -no-restore turns it off (it doesn't).
  if (scene === "update-ready" || scene === "update-ready-no-restore") {
    useSettings.setState({ restoreTabs: scene === "update-ready" });
    return { focus: null, after: (ready) => when(".upd-card", () => settled(ready)) };
  }
  // -sessions: a session is up, so the card says it will close. -busy: also a file from it is open in a local app
  // (Files › Edit), so Install and restart waits for it.
  if (scene === "update-ready-sessions" || scene === "update-ready-busy") {
    const s = useSessions.getState();
    const id = s.open({ hostId: "h-prod-db" }, "prod-db");
    s.markUp(id, "b-upd");
    if (scene === "update-ready-busy")
      useEdits.setState({
        rows: { e1: { tabId: id, name: "nginx.conf", editId: "ed-1", note: "editing nginx.conf", stopping: false } },
      });
    return { focus: id, after: (ready) => when(".upd-card", () => settled(ready)) };
  }
  if (scene === "update-installing")
    return {
      focus: null,
      after: (ready) =>
        when(".upd-card", () => {
          // The steps after the signature checked out, while it restarts (install_update itself is never called).
          useUpdates.setState({ installing: { step: "verified" } });
          when(".upd-steps", () => settled(ready));
        }),
    };
  if (scene === "update-about" || scene === "update-about-newest")
    return {
      focus: null,
      after: (ready) => answered(() => about(() => settled(ready))),
    };
  if (scene === "whats-new") return { focus: null, after: (ready) => when(".wn-dlg", () => settled(ready)) };
  if (scene === "whats-new-about")
    return {
      focus: null,
      after: (ready) =>
        about(() =>
          when(
            ".upd-about .btn",
            (b) => (b.click(), when(".wn-dlg", () => settled(ready))),
            (b) => b.textContent === "What's new",
          ),
        ),
    };
  return null;
}
