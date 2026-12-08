import { VAULT_EVENT } from "../bindings";
import { emit } from "@tauri-apps/api/event";
// Task 15u: harness scenes for M3Devices (A, B), M3Pairing (both sides, wrong code, expired, success) and M3Recovery
// (1, 2a, 2b, 3, 4a, 4b, 5, 5a, 5b, 6, 7, 8), checked by scripts/visual-check.ts. The mocked backend is in
// devicesIpc.ts; each scene drives the real UI to the board's state and calls `ready`.
import { openVault } from "../features/vaults/store";
import { requestEditor, useUi } from "../state/ui";
import { emitNearby } from "./nearbyIpc";

type Scene = { focus: string | null; after?: (ready: () => void) => void };

const waiting = (what: string) => void (document.documentElement.dataset.visualWaiting = what);
function when<T extends Element>(sel: string, then: (el: T) => void, pick: (el: T) => boolean = () => true): void {
  const el = [...document.querySelectorAll<T>(sel)].find(pick);
  if (el) return then(el);
  waiting(sel);
  requestAnimationFrame(() => when(sel, then, pick));
}
const text = (t: string) => (el: Element) => (el.textContent ?? "").trim().startsWith(t);
const label = (t: string) => (el: Element) => el.getAttribute("aria-label") === t;
const settled = (ready: () => void) => requestAnimationFrame(() => requestAnimationFrame(ready));
const done = (sel: string, ready: () => void) => () => when(sel, () => settled(ready));
const click = (sel: string, t: string, then: () => void) =>
  when<HTMLElement>(sel, (b) => (b.click(), requestAnimationFrame(then)), text(t));
function type(input: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const proto = input instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}
/** Types into the input or textarea whose label starts with `name`. */
const fill = (name: string, value: string) => {
  const el = [...document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea")].find(
    (i) => i.closest("label")?.textContent?.startsWith(name) ?? false,
  );
  if (el) type(el, value);
};

/** Settings › Devices, then `then` on the page. */
function devices(then?: (ready: () => void) => void): Scene {
  return {
    focus: null,
    after: (ready) => {
      useUi.getState().openTool("tool:settings");
      click(".set-nav-item", "Devices", () =>
        when(".dv-page .m-t tbody tr", () => (then ? then(ready) : settled(ready))),
      );
    },
  };
}
function security(then: (ready: () => void) => void): Scene {
  return {
    focus: null,
    after: (ready) => {
      useUi.getState().openTool("tool:settings");
      click(".set-nav-item", "Security", () => when(".dv-rk", () => then(ready)));
    },
  };
}
const menuFor = (name: string, then: () => void) =>
  when<HTMLElement>(
    ".dv-page .m-t button",
    (b) => (b.click(), when("[role=menu]", then)),
    label(`More actions for ${name}`),
  );

/** M3Devices A, B; M3Recovery 5, 5a, 5b, 6. */
function devicesScene(scene: string): Scene {
  // Plan 0.2 T2 (boards SafetyResetConfirm, SafetyResetUndo).
  if (scene === "devices-undo") return { focus: null, after: (ready) => when(".undo-reset", () => settled(ready)) };
  if (scene === "devices-reset")
    return {
      focus: null,
      after: (ready) => {
        useUi.getState().openTool("tool:settings");
        click(".set-danger button", "Reset this computer", done("[role=dialog] :is(.reset-loss, .reset-none)", ready));
      },
    };
  // Plan 0.2 T3 (boards SafetyBackups, SafetyRestoreConfirm, SafetyRestoreLocked, SafetyRestored).
  if (scene === "devices-backups" || scene === "devices-backup-restore")
    return {
      focus: null,
      after: (ready) => {
        useUi.getState().openTool("tool:settings");
        click(".set-nav-item", "Backups", () =>
          when(".backup-list li", () => {
            if (scene === "devices-backups") return void settled(ready);
            const third = document.querySelectorAll<HTMLElement>(".backup-list button")[2];
            third?.click();
            done("[role=dialog] .typed", ready)();
          }),
        );
      },
    };
  if (scene === "devices-backup-pick")
    return {
      focus: null,
      after: (ready) => click(".restore-ask button", "Restore a backup", done(".restore-pick", ready)),
    };
  if (scene === "devices-restored") return { focus: null, after: (ready) => when(".restored", () => settled(ready)) };
  if (scene === "devices-menu") return devices((ready) => menuFor("work-laptop", () => settled(ready)));
  if (scene === "devices-revoke" || scene === "devices-revoked")
    return devices((ready) =>
      menuFor("old-laptop", () =>
        click("[role=menuitem]", "Revoke", () => {
          if (scene === "devices-revoke") return done("[role=dialog] .callout", ready)();
          when<HTMLInputElement>("[role=dialog] .typed input", (i) => {
            type(i, "old-laptop");
            click("[role=dialog] button", "Revoke old-laptop", done("[role=dialog] .dv-rows", ready));
          });
        }),
      ),
    );
  // Task 15b (M3Nearby 1): Pairing and invites, with its switch off.
  if (scene === "devices-nearby")
    return devices((ready) =>
      when<HTMLElement>(".dv-nb .set-switch:enabled", (sw) => (sw.scrollIntoView({ block: "center" }), settled(ready))),
    );
  if (scene === "devices-rename")
    return devices((ready) =>
      menuFor("work-laptop", () => click("[role=menuitem]", "Rename", done("[role=dialog] input", ready))),
    );
  // The recovery key is in Security (F13); the scene names stay.
  if (scene === "devices-regen" || scene === "devices-regen-once")
    return security((ready) =>
      click(".set-page button", "Make a new recovery key", () => {
        if (scene === "devices-regen") return done("[role=dialog] .callout", ready)();
        when<HTMLInputElement>("[role=dialog] .typed input", (i) => {
          type(i, "new key");
          click("[role=dialog] button", "Make new key", done("[role=dialog] .dv-key", ready));
        });
      }),
    );
  return devices();
}

/** M3Pairing, existing device: Add device with the code typed and found (or not, or expired, or approved). */
function addScene(scene: string): Scene {
  return {
    focus: null,
    after: (ready) => {
      useUi.getState().openTool("tool:settings");
      click(".set-nav-item", "Devices", () => requestEditor({ kind: "device" }));
      when<HTMLInputElement>(".flyover input", (i) => {
        type(i, scene === "pair-add-wrong" || scene === "pair-add-nearby-wrong" ? "K7F 4QZ" : "K7F 4QX");
        click(".flyover button", "Find", () => {
          if (scene.startsWith("pair-add-nearby")) return addNearby(scene, ready);
          if (scene === "pair-add-wrong") return done(".flyover [role=alert]", ready)();
          if (scene === "pair-add") return done(".flyover .dv-words", ready)();
          click(".flyover button", "Approve studio-pc", () =>
            done(scene === "pair-added" ? ".flyover .dv-rows" : ".flyover [role=alert]", ready)(),
          );
        });
      });
    },
  };
}

const STUDIO = {
  request_id: "r1",
  digest: "d1",
  words: ["lamp", "orbit", "cedar", "nine", "velvet", "harbor"],
  name: "studio-pc",
  os: "Linux",
  fingerprint: "SHA256:c4Nf 7hQa Rt2m Vx8e",
};

/** Task 15b (M3Nearby 2a, 2c, 6, 7): Add device listening nearby after Find; a request received nearby; a network
 * that blocks discovery; a code the listener checked and refused. */
function addNearby(scene: string, ready: () => void) {
  if (scene === "pair-add-nearby-blocked") return when(".flyover .nb-notice", () => settled(ready));
  if (scene === "pair-add-nearby") return when(".flyover .nb-spin", () => settled(ready));
  const change =
    scene === "pair-add-nearby-found"
      ? ({ type: "Pairing", request: STUDIO } as const)
      : ({ type: "Ended", why: "wrong_code", reason: null } as const);
  when(".flyover .nb-spin", () =>
    emitNearby(change, () =>
      when(scene.endsWith("found") ? ".flyover .nb-chip" : ".flyover .nb-notice", () => settled(ready)),
    ),
  );
}

/** M3Pairing, new device (start screen), and M3Recovery 8's reverse check. */
function newScene(scene: string): Scene {
  return {
    focus: null,
    after: (ready) =>
      click(".gate button", "I already use Hopkeel", () => {
        fill("Personal vault repository address", "git@git.example.com:you/hopkeel-personal.git");
        fill("Passphrase for this device", "correct horse battery staple");
        fill("Confirm passphrase", "correct horse battery staple");
        fill("Device name", "studio-pc");
        // M3Nearby 3a, 3b: this pairing also looks on the network (the form's box).
        if (scene.endsWith("-nearby")) document.querySelector<HTMLInputElement>(".gate input[type=checkbox]")?.click();
        requestAnimationFrame(() =>
          click(".gate button", "Start pairing", () => {
            if (scene === "pair-new") return done(".pair-big", ready)();
            // Task 15b (M3Nearby 3a, 3b): also offering the code; delivered nearby, then approved.
            if (scene === "pair-new-nearby") return done(".nb-offer", ready)();
            if (scene === "pair-check-nearby")
              return emitNearby({ type: "Ended", why: "delivered", reason: null }, done(".pair-who .nb-chip", ready));
            if (scene === "pair-check") return done(".pair-who", ready)();
            if (scene === "pair-expired") return done("#pair-exp-h", ready)();
            when(".pair-who", () => click(".gate button", "It matches", done("#pair-done-h", ready)));
          }),
        );
      }),
  };
}

/** M3Recovery 1, 2a, 2b: the recovery key accepted, another device listed; then the confirm (offline too). */
function recoverScene(scene: string): Scene {
  return {
    focus: null,
    after: (ready) => {
      // 2b: this computer knows it is offline.
      if (scene === "recover-offline") Object.defineProperty(navigator, "onLine", { get: () => false });
      click(".gate button", "Use recovery key", () => {
        fill("Recovery key", "AGE-SECRET-KEY-1K7F4Q9XM2HTWR8DNV3ZCL6PYB5GAX2JEM9URT4SKW7QDF1NHZ8CVP3LBG6YAD5M");
        fill("New passphrase", "correct horse battery staple");
        fill("Confirm new passphrase", "correct horse battery staple");
        requestAnimationFrame(() =>
          click(".gate button", "Reset passphrase", () => {
            if (scene === "recover-ask") return done("#rec-ask-h", ready)();
            click(".gate button", "None of them work", done("#rec-conf-h", ready));
          }),
        );
      });
    },
  };
}

/** FirstRunStart, RestoreFromRepo 2–6: the start screen's three ways in, then each restore step. */
function restoreScene(scene: string): Scene {
  return {
    focus: null,
    after: (ready) => {
      if (scene === "firstrun-start") return done(".fr-choices", ready)();
      click(".gate button", "Restore from my repository", () => {
        if (scene === "restore-repo") {
          fill("Repository address", "git@git.example.com:you/hopkeel-personal.git");
          settled(ready);
          return;
        }
        fill("Repository address", "git@git.example.com:you/hopkeel-personal.git");
        requestAnimationFrame(() =>
          click(".gate button", "Next", () => {
            fill("Name this device", "home-pc");
            fill("Passphrase for this computer", "correct horse battery staple");
            const key = document.querySelector<HTMLInputElement>(".rr-key input");
            if (key) type(key, "AGE-SECRET-KEY-1RESTOREDEMO");
            if (scene === "restore-key") {
              settled(ready);
              return;
            }
            requestAnimationFrame(() =>
              click(".gate button", "Restore", () => {
                if (scene === "restore-running") {
                  const url = "git@git.example.com:you/hopkeel-personal.git";
                  void emit(VAULT_EVENT, { url, step: 1, label: "Connected to git.example.com" })
                    .then(() => emit(VAULT_EVENT, { url, step: 2, label: "Downloaded your personal vault" }))
                    .then(() => emit(VAULT_EVENT, { url, step: 3, label: "Opened it with your recovery key" }))
                    .then(done(".rr-steps li:nth-child(3)", ready));
                  return;
                }
                done(scene === "restore-recent" ? ".rr-devs" : ".rr-teams", ready)();
              }),
            );
          }),
        );
      });
    },
  };
}

export function deviceScene(scene: string): Scene | null {
  if (scene === "firstrun-start" || scene.startsWith("restore-")) return restoreScene(scene);
  if (scene.startsWith("devices-")) return devicesScene(scene);
  if (scene.startsWith("pair-add")) return addScene(scene);
  if (scene.startsWith("pair-")) return newScene(scene);
  if (scene.startsWith("recover-")) return recoverScene(scene);
  // M3Recovery 3: the team vault this device can't read since it was recovered.
  if (scene === "recovered-team")
    return { focus: null, after: (ready) => (openVault("t1", "overview"), when(".v-nrow", () => settled(ready))) };
  // M3Recovery 4a, 4b, 7: Members & access.
  if (scene.startsWith("members-replace") || scene === "members-oneadmin")
    return {
      focus: null,
      after: (ready) => {
        openVault("t1", "members");
        when(".m-t", () => {
          if (scene === "members-oneadmin") return done(".v-nrow", ready)();
          when<HTMLElement>(
            ".m-t button",
            (b) => {
              b.click();
              when("[role=menu]", () => {
                if (scene === "members-replace-menu") return void settled(ready);
                click("[role=menuitem]", "Replace devices", () =>
                  click(".flyover button", "Choose file", done(".flyover .m-match", ready)),
                );
              });
            },
            label("More actions for Marco"),
          );
        });
      },
    };
  return null;
}
