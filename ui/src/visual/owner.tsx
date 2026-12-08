// Owner R1 (boards OwnerTabs, OwnerVaultTab): the vault tab and its menu with the tabs on top; the left bar expanded,
// grouped by vault, collapsed and peeking; Settings › Appearance › Tabs; the strip's menu; the Keychain header. The
// team vault "Platform team" is ipc.ts's (VS scenes). Settings are set in the store only, never saved, so no scene
// leaks its tab mode into the next one. owner-left-peek: the runner moves a real pointer over the bar (visual-check.ts).
import { useFiles } from "../features/files/useSftp";
import { rememberOs } from "../features/os/osCache";
import { openSyncCenter } from "../features/vaults/center/store";
import { openVault, showVault } from "../features/vaults/store";
import { useSync } from "../features/vaults/sync";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { useSettings } from "../state/tabs";
import { useUi } from "../state/ui";
import type { PaneNode } from "../features/panes/panes";
import {
  PRESETS,
  TAB_MIME,
  fill,
  openLayout,
  saveLayout,
  startSketch,
  togglePick,
  useSplit,
} from "../features/split/split";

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
            openSyncCenter("t1");
            when(".sc-row", () => settled(ready));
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
      if (
        scene === "owner-r2-settings" ||
        scene === "owner-r2-settings-member" ||
        scene.startsWith("owner-r2-signs-in-as")
      )
        return inView(() => {
          openVault("t1", "settings");
          when(".vs-swatches", () => settled(ready));
        });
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

/** Runs `then` once `find` finds something (a tree folder or a menu item by its text). */
function whenFound<T extends Element>(what: string, find: () => T | null | undefined, then: (el: T) => void): void {
  const el = find();
  if (el) return then(el);
  waiting(what);
  requestAnimationFrame(() => whenFound(what, find, then));
}
const byText = <T extends HTMLElement>(sel: string, text: string) =>
  // A tree item starts with its caret (▸) and icon: the name is the first letters.
  [...document.querySelectorAll<T>(sel)].find((e) => e.textContent?.replace(/^[^\p{L}]+/u, "").startsWith(text));

/** Owner R3 (OwnerCopyMove), Personal in view: A Personal's prod/ menu, B the picker on Platform team › prod, C the
 * confirm with the jump host ticked, D1 the result line, D2 what waits to be sent, in the Sync center, E a refusal in the picker,
 * F the confirm with an identity still used here. */
function r3Scene(scene: string): Scene {
  const menu = (then: () => void) =>
    loaded(() =>
      whenFound(
        "Personal's prod folder",
        () => byText<HTMLElement>(".tree [role=treeitem]", "prod"),
        (prod) => {
          const r = prod.getBoundingClientRect();
          const at = { clientX: r.left + 40, clientY: r.top + r.height / 2 };
          prod.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, ...at }));
          when(".menu[data-open]", then);
        },
      ),
    );
  const picker = (then: () => void) =>
    menu(() =>
      whenFound(
        "Move to…",
        () => byText<HTMLElement>(".menu [role=menuitem]", "Move to…"),
        (item) => {
          item.click();
          when<HTMLInputElement>('.cm-dests input[aria-label="Platform team › prod"]', (r) => {
            r.click();
            when(".cm-dest[data-on=true]", then);
          });
        },
      ),
    );
  const next = (sel: string, then: () => void) =>
    when<HTMLButtonElement>(".dlg .dlg-actions .btn-primary:not(:disabled)", (b) => {
      b.click();
      when(sel, then);
    });
  return {
    focus: null,
    after: (ready) => {
      if (scene === "owner-r3-a") return menu(() => settled(ready));
      if (scene === "owner-r3-unfinished") return loaded(() => when(".v-foot .v-loud", () => settled(ready)));
      if (scene === "owner-r3-b") return picker(() => settled(ready));
      if (scene === "owner-r3-e") return picker(() => next(".dlg [role=alert]", () => settled(ready)));
      if (scene === "owner-r3-c" || scene === "owner-r3-f")
        return picker(() => next(".cm-also input:checked", () => settled(ready)));
      return picker(() =>
        next(".cm-also input:checked", () =>
          next(".cm-done", () => {
            if (scene === "owner-r3-d1") return settled(ready);
            showVault("t1");
            openSyncCenter("t1");
            return when(".sc-row", () => settled(ready));
          }),
        ),
      );
    },
  };
}

/** Owner R4 (OwnerTabs, split across vaults), left bar or tabs on top: picks with the tray, the layouts with a fifth
 * pick refused and a saved layout, the sketch, three sessions from two vaults, and a tab dragged onto a pane. */
function r4Scene(scene: string): Scene {
  const top = scene.startsWith("owner-r4-top");
  useSettings.setState({ tabMode: top ? "top" : "left", barWidth: 300, barCollapsed: false, groupByVault: false });
  const { focus, ended } = sessions();
  const [local, api, waits, prod, stg] = Object.keys(st().sessions) as [string, string, string, string, string];
  useSplit.setState({ picked: [], refused: false, tree: null, sketching: false, saved: [], dragging: null });
  const pick = (ids: string[]) => ids.forEach(togglePick);
  const three = () => {
    pick([api, local, waits]);
    openLayout(PRESETS[3]?.[0]?.shape as PaneNode);
  };
  /** A tab dragged over a pane: the drop feedback, as Chrome shows it mid-drag. */
  const dragOver = (tab: string, on: string, fx: number, fy: number) =>
    when<HTMLElement>(`[id="panel-${on}"][data-view]`, (p) => {
      useSplit.setState({ dragging: tab });
      const dt = new DataTransfer();
      dt.setData(TAB_MIME, tab);
      const r = p.getBoundingClientRect();
      const at = { clientX: r.left + r.width * fx, clientY: r.top + r.height * fy };
      p.dispatchEvent(new DragEvent("dragover", { bubbles: true, cancelable: true, dataTransfer: dt, ...at }));
    });
  return {
    focus,
    after: (ready) =>
      loaded(() => {
        ended();
        showVault("t1");
        if (scene === "owner-r4-pick" || scene === "owner-r4-top-pick") {
          pick([waits, local, api]);
          return when(".pick-tray", () => settled(ready));
        }
        if (scene === "owner-r4-layouts") {
          // A saved layout for four: one wide pane on top, three below.
          saveLayout("GPU watch", {
            kind: "split",
            dir: "column",
            ratio: 0.6,
            a: { kind: "leaf", sessionId: "0" },
            b: fill(PRESETS[3]?.[1]?.shape as PaneNode, ["1", "2", "3"]),
          });
          pick([api, local, waits]);
          when(".pick-tray", () => {
            pick([prod, stg]);
            when(".tray-note", () => settled(ready));
          });
          return;
        }
        if (scene === "owner-r4-sketch") {
          pick([api, local, waits]);
          startSketch();
          const cell = (k: string) => document.querySelector<HTMLElement>(`[data-cell="${k}"]`);
          // One step per frame, so each state update lands before the next event reads it.
          const steps = [
            ["0,0", "1,2"],
            ["2,0", "3,1"],
            ["2,2", "3,2"],
          ].flatMap(([a = "", b = ""]) => [
            () => cell(a)?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })),
            () => cell(b)?.dispatchEvent(new PointerEvent("pointerover", { bubbles: true })),
            () => cell(b)?.dispatchEvent(new PointerEvent("pointerup", { bubbles: true })),
          ]);
          const run = (i: number) => {
            if (i === steps.length)
              return whenFound(
                "three sketched panes",
                () => document.querySelectorAll(".sketch-pane")[2],
                () => settled(ready),
              );
            steps[i]?.();
            requestAnimationFrame(() => run(i + 1));
          };
          return when(".sketch-grid", () => run(0));
        }
        if (scene === "owner-r4-reshape") {
          three();
          dragOver(stg, local, 0.5, 0.92);
          return when(".view-drop", () => settled(ready));
        }
        if (scene === "owner-r4-top-drag") {
          pick([local, api]);
          openLayout(PRESETS[2]?.[0]?.shape as PaneNode);
          dragOver(waits, api, 0.95, 0.5);
          return when(".view-drop", () => settled(ready));
        }
        three();
        when("[data-view][data-focused]", () => settled(ready));
      }),
  };
}

/** Owner 2026-11-23 (M3SyncCenter), one scene per board frame: all vaults, what goes out, looking before sending,
 * after sending, changes that came in, accepting from the top (pointer on the third Accept: visual-check.ts), many
 * changes scrolled to the bottom (sticky header), when sync can't finish, and getting there (the header button). */
function scScene(scene: string): Scene {
  const at = (vault: string | undefined, sel: string, then: () => void) =>
    loaded(() => {
      showVault("t1");
      openSyncCenter(vault);
      when(sel, then);
    });
  return {
    focus: null,
    after: (ready) => {
      if (scene === "owner-sc-header") return loaded(() => when(".sc-btn .bell-badge", () => settled(ready)));
      if (scene === "owner-sc-all") return at(undefined, ".sc-ar", () => settled(ready));
      if (scene === "owner-sc-came-in" || scene === "owner-sc-accept") return at("v1", ".sc-row", () => settled(ready));
      if (scene === "simple-sync-refused") return at("t1", ".sc-list .sc-row", () => settled(ready));
      if (scene === "simple-remove-refused")
        return at("t1", ".sc-prob .btn", () => {
          const open = [...document.querySelectorAll<HTMLElement>(".sc-prob .btn")].find(
            (b) => b.textContent === "Remove refused changes…",
          );
          open?.click();
          when("[role=dialog] .sc-rml li", () => settled(ready));
        });
      if (scene.startsWith("owner-sc-many"))
        return at("v1", ".sc-row:nth-child(12)", () => {
          const body = document.querySelector(".sc-body");
          if (body) body.scrollTop = body.scrollHeight;
          settled(ready);
        });
      if (scene === "owner-sc-edit")
        // Edit everywhere (owner, 2026-12-05): the second waiting row's menu, opened from the keyboard.
        return at("t1", ".sc-row:nth-child(2) .sc-acts [aria-label^='More actions']", () => {
          const b = document.querySelector<HTMLElement>(".sc-row:nth-child(2) .sc-acts [aria-label^='More actions']");
          b?.focus();
          b?.click();
          when("[role=menu]", () => settled(ready));
        });
      if (scene === "owner-sc-diff")
        return at("t1", ".sc-row:nth-child(3)", () => {
          document.querySelector<HTMLElement>(".sc-row:nth-child(3) .link-btn")?.click();
          when(".sc-diff .ch-card", () => settled(ready));
        });
      if (scene === "owner-sc-sent")
        return at("t1", ".sc-row", () => {
          document.querySelector<HTMLElement>(".sc-sech .btn-primary")?.click();
          when(".sc-ok:not(:empty)", () => settled(ready));
        });
      return at("t1", ".sc-row:nth-child(3)", () => settled(ready));
    },
  };
}

export function ownerScene(scene: string): Scene | null {
  if (scene.startsWith("owner-sc-") || scene === "simple-sync-refused" || scene === "simple-remove-refused")
    return scScene(scene);
  if (scene.startsWith("owner-r4-")) return r4Scene(scene);
  if (scene.startsWith("owner-r2-")) return r2Scene(scene);
  if (scene.startsWith("owner-r3-")) return r3Scene(scene);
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
