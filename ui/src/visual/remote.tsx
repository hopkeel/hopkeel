// M3b G4/G5: remote desktop scenes, each with tabs on top and with tabs on the left ("-left"): Settings › Remote
// desktop, a server's folder in Hosts signed out, signed in, signing in (single sign-on) and failing to load, an RDP
// tab connecting, connected, reconnecting, ended by the server, expired, restored and on a removed server, a letterboxed
// VNC tab, the capture hint, split view beside a terminal, and the Add server, password and one-time code flyovers.
// M3b G8 (boards GuacHosts, GuacSignIn): a connection's details card, and adding a server through its address, its
// password fields or single sign-on, then its one-time code.
// The mocked backend is remoteIpc.ts's.
import { HINT_KEY } from "../features/remote/capture";
import { useSplit } from "../features/split/split";
import type { GuacField } from "../bindings";
import { useSessions, type RemoteTarget } from "../state/sessions";
import { useSettings } from "../state/tabs";
import { requestEditor, useUi, type EditorTarget } from "../state/ui";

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
/** Types `value` into a React-controlled input, as a person would. */
function typeInto(input: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}
/** Fills the dialog's fields in order, then presses its primary button. */
function submitDialog(values: readonly string[]) {
  const inputs = [...document.querySelectorAll<HTMLInputElement>("[role=dialog] input:not([readonly])")];
  values.forEach((v, i) => {
    const el = inputs[i];
    if (el) typeInto(el, v);
  });
  requestAnimationFrame(() => document.querySelector<HTMLButtonElement>("[role=dialog] .btn-primary")?.click());
}

const OFFICE: RemoteTarget = {
  serverId: "gs-work",
  serverName: "Work desktops",
  dataSource: "postgresql",
  connectionId: "1",
  protocol: "rdp",
};

const USER: GuacField = { name: "username", kind: { kind: "Username" } };
const PASS: GuacField = { name: "password", kind: { kind: "Password" } };
const CODE: GuacField = { name: "guac-totp", kind: { kind: "Code" } };

export function remoteScene(scene: string): Scene | null {
  if (!scene.startsWith("rd-")) return null;
  const left = scene.endsWith("-left");
  const base = left ? scene.slice(0, -"-left".length) : scene;
  useSettings.setState({ tabMode: left ? "left" : "top", barWidth: 300, barCollapsed: false, groupByVault: false });
  useUi.setState({ railOpen: base === "rd-details" });
  // Scenes share one profile: the first-time capture hint would show in whichever scene runs first.
  if (base === "rd-hint") localStorage.removeItem(HINT_KEY);
  else localStorage.setItem(HINT_KEY, "1");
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
  // The flyovers, over Hosts: the opener registers in an effect, so ask again each frame until the dialog is up.
  const FLY: Record<string, EditorTarget> = {
    "rd-add": { kind: "guac-add" },
    "rd-password": { kind: "guac-signin", serverId: "gs-lab", fields: [USER, PASS] },
    "rd-code": { kind: "guac-signin", serverId: "gs-lab", fields: [CODE] },
  };
  // Adding a server: the address, then (once the server says how it signs in) its fields or single sign-on, then
  // the code.
  if (base.startsWith("rd-add-"))
    return {
      focus: null,
      after: (ready) => {
        const open = () => {
          if (document.querySelector("[role=dialog]")) return;
          requestEditor({ kind: "guac-add" });
          requestAnimationFrame(open);
        };
        open();
        when("[role=dialog] input", () => {
          submitDialog(["https://desk.example.org/guacamole/"]);
          const done = () => void setTimeout(() => settled(ready), 250);
          if (base === "rd-add-sso") when("[role=dialog] .si-ok", done);
          else
            when("[role=dialog] input[type=password]", () => {
              if (base === "rd-add-password") done();
              else {
                submitDialog(["jdoe", "correct-horse"]);
                when("[role=dialog] .code-boxes", done);
              }
            });
        });
      },
    };
  const fly = FLY[base];
  if (fly)
    return {
      focus: null,
      after: (ready) => {
        const open = () => {
          if (document.querySelector("[role=dialog]")) return;
          requestEditor(fly);
          requestAnimationFrame(open);
        };
        open();
        when("[role=dialog] input", () => setTimeout(() => settled(ready), 250));
      },
    };
  if (
    base === "rd-folder-out" ||
    base === "rd-folder-in" ||
    base === "rd-sso" ||
    base === "rd-folder-error" ||
    base === "rd-details"
  )
    return {
      focus: null,
      after: (ready) =>
        when<HTMLElement>(
          '[role="treeitem"]',
          (t) => {
            t.click();
            t.blur();
            if (base === "rd-folder-out") when(".rf-state .btn-primary", () => settled(ready));
            else if (base === "rd-sso") when(".rf-state [role=status]", () => settled(ready));
            else if (base === "rd-folder-error") when(".rf-state [role=alert]", () => settled(ready));
            else if (base === "rd-details")
              // The details card follows the row the list is on.
              when<HTMLElement>(
                ".rf-grid tbody tr",
                (r) => {
                  // The headless page has no window focus, so focus() fires no event: send React's own.
                  r.dispatchEvent(new FocusEvent("focusin", { bubbles: true }));
                  when(".rcard-title", () => settled(ready), named("Credentials"));
                },
                (r) => r.querySelector(".rf-label")?.textContent === "Office desktop",
              );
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
  const target: RemoteTarget =
    base === "rd-vnc"
      ? { ...OFFICE, connectionId: "6", protocol: "vnc" }
      : base === "rd-gone"
        ? { ...OFFICE, serverId: "gs-old", serverName: "Old desktops" }
        : OFFICE;
  const rd = s.open({ remote: target }, base === "rd-vnc" ? "Reception kiosk" : "Office desktop");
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
  const WAIT: Record<string, string> = {
    "rd-connecting": ".rd .rd-card",
    "rd-reconnecting": ".rd .rd-card",
    "rd-ended": '.rd[data-state="closed"] .rd-card',
    "rd-expired": '.rd[data-state="closed"] .rd-card',
    "rd-gone": '.rd[data-state="closed"] .rd-card',
    "rd-credentials": '.rd[data-state="closed"] .rd-card',
    "rd-list-failed": '.rd[data-state="closed"] .rd-card',
    "rd-hint": '.rd[data-state="up"] .rd-note',
  };
  const wait = WAIT[base] ?? '.rd[data-state="up"] .rd-display canvas';
  // The reconnecting scene waits for the retry's own words, not the first connect's.
  const pick = base === "rd-reconnecting" ? named("Reconnecting") : undefined;
  // G7: the display focused and capturing (the strip says so), the clipboard panel open, and full screen with its bar.
  const focusDisplay = (then: () => void) =>
    when<HTMLElement>('.rd[data-state="up"] .rd-display canvas', () => {
      const d = document.querySelector<HTMLElement>(".rd-display");
      d?.focus();
      d?.dispatchEvent(new FocusEvent("focus"));
      d?.dispatchEvent(new FocusEvent("focusin", { bubbles: true }));
      then();
    });
  if (base === "rd-captured")
    return { focus: rd, after: (ready) => focusDisplay(() => when(".rd-strip-keys", () => settled(ready))) };
  if (base === "rd-clip")
    return {
      focus: rd,
      after: (ready) =>
        focusDisplay(() =>
          when<HTMLElement>('.rd-bar [aria-label="Clipboard"]', (b) => {
            b.click();
            when(".rd-clip textarea", () => setTimeout(() => settled(ready), 150));
          }),
        ),
    };
  if (base === "rd-full")
    return {
      focus: rd,
      after: (ready) =>
        when<HTMLElement>('.rd[data-state="up"] .rd-bar [aria-label="Full screen"]', (b) => {
          b.click();
          when<HTMLElement>('.rd[data-full] .rd-bar [aria-label="Exit full screen"]', (x) => {
            // The bar shows while it holds focus, as it does when the pointer touches the top edge.
            x.focus();
            setTimeout(() => settled(ready), 250);
          });
        }),
    };
  // The headless page never has focus, so focusing the display sends no focus event: send it, as a focused window does.
  if (base === "rd-hint")
    return {
      focus: rd,
      after: (ready) =>
        when<HTMLElement>('.rd[data-state="up"] .rd-display', (d) => {
          d.dispatchEvent(new FocusEvent("focus"));
          when(".rd-note", () => setTimeout(() => settled(ready), 150));
        }),
    };
  return { focus: rd, after: (ready) => when(wait, () => setTimeout(() => settled(ready), 150), pick) };
}
