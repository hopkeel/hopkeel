// Owner R1 (boards OwnerTabs, OwnerVaultTab): the vault tab and its menu with the tabs on top; the left bar expanded,
// grouped by vault, collapsed and peeking; Settings › Appearance › Tabs; the strip's menu; the Keychain header. The
// team vault "Platform team" is ipc.ts's (VS scenes). Settings are set in the store only, never saved, so no scene
// leaks its tab mode into the next one. owner-left-peek: the runner moves a real pointer over the bar (visual-check.ts).
import { useFiles } from "../features/files/useSftp";
import { rememberOs } from "../features/os/osCache";
import { openSendSheet } from "../features/vaults/ReadyToSend";
import { openVault, showVault } from "../features/vaults/store";
import { useSync } from "../features/vaults/sync";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { useSettings } from "../state/tabs";
import { useUi } from "../state/ui";

type Scene = { focus: string | null; after?: (ready: () => void) => void };

const st = () => useSessions.getState();
const UBUNTU = { id: "ubuntu", id_like: ["debian"], pretty: "Ubuntu 24.04", kernel: null, arch: null };
const DEBIAN = { id: "debian", id_like: [], pretty: "Debian 12", kernel: null, arch: null };
const waiting = (what: string) => void (document.documentElement.dataset.visualWaiting = what);
function when<T extends Element>(sel: string, then: (el: T) => void): void {
  const el = document.querySelector<T>(sel);
  if (el) return then(el);
  waiting(sel);
  requestAnimationFrame(() => when(sel, then));
}
const settled = (ready: () => void) => requestAnimationFrame(() => requestAnimationFrame(ready));
const upNow = (id: string) => st().markUp(id, `b-${id}`);

/** Sessions from both vaults, in the states the boards draw: up, needs you, finished unseen, dropped. `ended` closes
 * two of them once the shell is up (it marks a tab finished only while it is mounted and the tab is out of sight). */
function sessions(): { focus: string; ended: () => void } {
  rememberOs("h-prod-db", UBUNTU);
  rememberOs("h-team-api", DEBIAN);
  rememberOs("h-staging", UBUNTU);
  const local = st().open({ local: true }, "Local · zsh");
  upNow(local);
  const api = st().open({ hostId: "h-team-api" }, "api-1");
  upNow(api);
  const waits = st().open({ hostId: "h-team-api" }, "api-1 (deploy)");
  upNow(waits);
  const prod = st().open({ hostId: "h-prod-db" }, "prod-db");
  upNow(prod);
  const stg = st().open({ hostId: "h-staging" }, "staging-web");
  upNow(stg);
  useFiles.setState({
    // why: a minimal transfer row for the "needs you" mark; only its tab and Conflict state are read here.
    rows: {
      r1: {
        id: "r1",
        tabId: waits,
        target: "app.conf",
        state: { type: "Conflict", data: { name: "app.conf" } },
      } as never,
    },
  });
  const ended = () => {
    st().applyEvent(stg, { type: "Closed", data: { reason: "Connection lost", hop: null } });
    st().applyEvent(prod, { type: "Exit", data: 0 });
  };
  return { focus: api, ended };
}
/** Runs `then` once the vault list has loaded (the team vault can only come into view then). */
function loaded(then: () => void): void {
  if (useHosts.getState().vaults.length) return then();
  waiting("the vault list");
  requestAnimationFrame(() => loaded(then));
}

/** Owner R2 (OwnerVaultFocus): the team vault in view, then each new screen. */
function r2Scene(scene: string): Scene {
  const inView = (then: () => void) =>
    loaded(() => {
      showVault("t1");
      requestAnimationFrame(then);
    });
  const keys = (then: () => void) =>
    inView(() =>
      when<HTMLElement>('[id="tab-tool:keychain"]', (t) => {
        t.click();
        when<HTMLElement>("#kc-keys", (k) => {
          k.click();
          when(".kc-new", then);
        });
      }),
    );
  return {
    focus: null,
    after: (ready) => {
      if (scene === "owner-r2-ready")
        return inView(() =>
          when(".v-fnote", () => {
            openSendSheet("t1");
            when(".rs-row", () => settled(ready));
          }),
        );
      if (scene === "owner-r2-came-in") {
        useSync.setState({ cameIn: { t1: 2 } });
        return inView(() => when(".v-fnote", () => settled(ready)));
      }
      if (scene === "owner-r2-helper") return inView(() => when(".v-foot .v-loud", () => settled(ready)));
      if (scene === "owner-r2-palette")
        return inView(() =>
          when(".cmd-pill", () => {
            document.body.dispatchEvent(
              new KeyboardEvent("keydown", { key: "k", ctrlKey: true, bubbles: true, cancelable: true }),
            );
            when<HTMLInputElement>(".palette input", (input) => {
              Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "prod");
              input.dispatchEvent(new Event("input", { bubbles: true }));
              when<HTMLElement>(".pal-more", (more) => {
                more.click();
                when(".palette [role=group] .pal-head", () => settled(ready));
              });
            });
          }),
        );
      if (scene === "owner-r2-settings" || scene === "owner-r2-settings-member")
        return inView(() => {
          openVault("t1", "settings");
          when(".vs-swatches", () => settled(ready));
        });
      if (scene === "owner-r2-keychain-member") return keys(() => when(".kc-new .hint", () => settled(ready)));
      if (scene === "owner-r2-first-secret")
        return keys(() =>
          when<HTMLButtonElement>(".kc-new .btn-primary", (b) => {
            b.click();
            when<HTMLInputElement>("[role=dialog] input[required]", (input) => {
              Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "ARIA-GPU-Deploy");
              input.dispatchEvent(new Event("input", { bubbles: true }));
              requestAnimationFrame(() => {
                input.form?.requestSubmit();
                when(".dlg .dlg-actions .btn + .btn + .btn", () => settled(ready));
              });
            });
          }),
        );
      return inView(() => when(".v-foot", () => settled(ready)));
    },
  };
}

export function ownerScene(scene: string): Scene | null {
  if (scene.startsWith("owner-r2-")) return r2Scene(scene);
  if (!scene.startsWith("owner-")) return null;
  const left = scene.startsWith("owner-left");
  useSettings.setState({
    tabMode: left ? "left" : "top",
    barWidth: 300,
    barCollapsed: scene.startsWith("owner-left-collapsed") || scene === "owner-left-peek",
    expandOnHover: true,
    groupByVault: scene === "owner-left-grouped" || scene === "owner-left-collapsed-grouped",
  });
  if (scene === "owner-settings-tabs")
    return {
      focus: null,
      after: (ready) => {
        useUi.setState({ settingsFocus: "tabs" });
        useUi.getState().openTool("tool:settings");
        when(".set-pics", () => settled(ready));
      },
    };
  if (scene === "owner-keychain")
    return {
      focus: null,
      after: (ready) => {
        when<HTMLElement>('[id="tab-tool:keychain"]', (t) => {
          t.click();
          when(".kc-in", () => settled(ready));
        });
      },
    };
  const { focus, ended } = sessions();
  return {
    focus,
    after: (ready) =>
      loaded(() => {
        ended();
        showVault("t1");
        if (scene === "owner-vault-menu")
          return when<HTMLElement>(".vault-switch", (b) => {
            b.click();
            when(".vault-menu", () => settled(ready));
          });
        if (scene === "owner-strip-menu")
          return when<HTMLElement>(".tabstrip", (s) => {
            const r = s.getBoundingClientRect();
            const at = { clientX: r.right - 40, clientY: r.top + r.height / 2 };
            s.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, ...at }));
            when(".menu[data-open]", () => settled(ready));
          });
        when(left ? ".lbar" : ".vault-switch", () => settled(ready));
      }),
  };
}
