// M3b G4/G5: remote desktop scenes, each with tabs on top and with tabs on the left ("-left"): Settings › Remote
// desktop, a server's folder in Hosts signed out and signed in, an RDP tab connecting, connected and ended, and split
// view with an RDP tab beside a terminal. The mocked backend is remoteIpc.ts's.
import { HINT_KEY } from "../features/remote/capture";
import { useSplit } from "../features/split/split";
import { useSessions, type RemoteTarget } from "../state/sessions";
import { useSettings } from "../state/tabs";
import { useUi } from "../state/ui";

type Scene = { focus: string | null; after?: (ready: () => void) => void };

const waiting = (what: string) => void (document.documentElement.dataset.visualWaiting = what);
function when<T extends Element>(sel: string, then: (el: T) => void, pick: (el: T) => boolean = () => true): void {
  const el = [...document.querySelectorAll<T>(sel)].find(pick);
  if (el) return then(el);
  waiting(sel);
  requestAnimationFrame(() => when(sel, then, pick));
}
const settled = (ready: () => void) => requestAnimationFrame(() => requestAnimationFrame(ready));
const named = (t: string) => (el: Element) => (el.textContent ?? "").trim().startsWith(t);

const OFFICE: RemoteTarget = {
  serverId: "gs-work",
  serverName: "Work desktops",
  dataSource: "postgresql",
  connectionId: "1",
  protocol: "rdp",
};

export function remoteScene(scene: string): Scene | null {
  if (!scene.startsWith("rd-")) return null;
  const left = scene.endsWith("-left");
  const base = left ? scene.slice(0, -"-left".length) : scene;
  useSettings.setState({ tabMode: left ? "left" : "top", barWidth: 300, barCollapsed: false, groupByVault: false });
  useUi.setState({ railOpen: false });
  // Scenes share one profile: the first-time capture hint would show in whichever scene runs first.
  localStorage.setItem(HINT_KEY, "1");
  const s = useSessions.getState();
  // A terminal tab beside the remote one, as in real use.
  const term = s.open({ hostId: "h-prod-db" }, "prod-db");
  s.markUp(term, "b-rd");

  if (base === "rd-settings")
    return {
      focus: null,
      after: (ready) => {
        // openTool is a stub until the shell registers it in an effect: ask again each frame until Settings is up.
        const open = () => {
          if (document.querySelector(".set-nav-item")) return;
          useUi.getState().openTool("tool:settings");
          requestAnimationFrame(open);
        };
        open();
        when<HTMLElement>(
          ".set-nav-item",
          (b) => {
            b.click();
            when(".rds-server .rds-meta", () => settled(ready), named("Signs in"));
          },
          named("Remote desktop"),
        );
      },
    };
  if (base === "rd-folder-out" || base === "rd-folder-in")
    return {
      focus: null,
      after: (ready) =>
        when<HTMLElement>(
          '[role="treeitem"]',
          (t) => {
            t.click();
            t.blur();
            if (base === "rd-folder-out") when(".rf-state .btn-primary", () => settled(ready));
            else when(".rf-grid tbody tr", () => settled(ready));
          },
          (el) => named("Work desktops")(el.querySelector(".ti-label") ?? el),
        ),
    };

  // A tab restored after a restart, its server signed out: opened, it asks to sign in first.
  if (base === "rd-restored") {
    const [back] = s.restore([
      { target: { hostId: null, quick: null, remote: OFFICE }, title: "Office desktop", pinned: false },
    ]);
    return {
      focus: back ?? null,
      after: (ready) => {
        if (back) useSessions.getState().reconnect(back);
        when('.rd[data-state="closed"] .rd-card', () => settled(ready));
      },
    };
  }
  const rd = s.open({ remote: OFFICE }, "Office desktop");
  if (base === "rd-split")
    useSplit.setState({
      tree: {
        kind: "split",
        dir: "row",
        ratio: 0.5,
        a: { kind: "leaf", sessionId: rd },
        b: { kind: "leaf", sessionId: term },
      },
    });
  const wait =
    base === "rd-connecting"
      ? ".rd .rd-card"
      : base === "rd-ended"
        ? '.rd[data-state="closed"] .rd-card'
        : '.rd[data-state="up"] .rd-display canvas';
  return { focus: rd, after: (ready) => when(wait, () => setTimeout(() => settled(ready), 150)) };
}
