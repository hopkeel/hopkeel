import { useTour } from "../features/onboarding/tourStore";
// Task 10b: harness scenes for the team-vault screens (M3AddVault, M3NewTeamVault, M3VaultHome, M3VaultSettings,
// M3RemoveVault, and the Hosts nav with a team section), checked by scripts/visual-check.ts. The mocked backend is
// in ipc.ts (VS); each scene drives the real UI to the board's state and calls `ready`.
import { requestEditor, setActive, useUi } from "../state/ui";
import { openVault, showVault, type VaultSection } from "../features/vaults/store";
import { useHosts } from "../state/hosts";
import { ADDED_CLOSE_MS } from "../features/vaults/AddVault";

/** Brings the team vault into view once the vault list has loaded, then runs `then`. */
function teamInView(then: () => void): void {
  if (!useHosts.getState().vaults.some((v) => v.id === "t1")) return void requestAnimationFrame(() => teamInView(then));
  showVault("t1");
  then();
}
import { onSyncEvent, useSync } from "../features/vaults/sync";
import { useNotices } from "../features/notify/store";
import { ACTIVITY_LINK } from "./reviewIpc";
import { onReencrypt } from "../features/vaults/members/reencrypt";
import type { JoinEvent, ReencryptEvent } from "../bindings";
import { KEYCHAIN } from "../app/Tabs";
import { onJoin } from "../features/vaults/join/JoinHost";
import { openJoin } from "../features/vaults/join/JoinVault";
import { VISUAL_INVITE_TEXT } from "./ipc";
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
function type(input: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}
const settled = (ready: () => void) => requestAnimationFrame(() => requestAnimationFrame(ready));
const URL_SSH = "git@git.example.com:platform/hopkeel-vault.git";
const URL_HTTPS = "https://git.example.com/platform/hopkeel-vault.git";

const field = (label: string) => (el: HTMLInputElement) => el.closest("label")?.textContent?.startsWith(label) ?? false;
const fill = (label: string, value: string, then: () => void) =>
  when<HTMLInputElement>(".flyover input", (i) => (type(i, value), requestAnimationFrame(then)), field(label));

/** A vault added without asking closes its stepper by itself after `ADDED_CLOSE_MS`: held open so the scene can be
 * checked and shot. Only that one timer is dropped. */
function holdAddedOpen(): void {
  const real = window.setTimeout.bind(window);
  // as: the same signature, with one delay dropped
  window.setTimeout = ((fn: TimerHandler, ms?: number, ...rest: unknown[]) =>
    ms === ADDED_CLOSE_MS ? 0 : real(fn, ms, ...rest)) as typeof window.setTimeout;
}

/** The Add flyover: A clone (ssh, identity), B first sync, C https token refused; create and its failure; a vault
 * added without asking, and one whose admins changed (UsabilityAutoAdd). */
function add(scene: string): Scene {
  const create = scene.startsWith("vault-create");
  const https = scene === "vault-add-https";
  return {
    focus: null,
    after: (ready) => {
      requestEditor({ kind: "vault", mode: create ? "create" : "clone" });
      const click = (sel: string, label: string, then: () => void) =>
        when<HTMLButtonElement>(sel, (b) => (b.click(), requestAnimationFrame(then)), text(label));
      const finish = (sel: string) => when(sel, () => settled(ready));
      const submit = (label: string, done: string) => click(".flyover button", label, () => finish(done));
      const pickIdentity = (then: () => void) =>
        click(".flyover [role=radio]", "Identity from the Keychain", () =>
          when<HTMLSelectElement>(".flyover select", (sel) => {
            Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")?.set?.call(sel, "i-git");
            sel.dispatchEvent(new Event("change", { bubbles: true }));
            requestAnimationFrame(then);
          }),
        );
      const afterUrl = () => {
        if (https)
          return click(".flyover [role=radio]", "Sealed token", () =>
            fill("Access token", "ghp_exampletoken", () => submit("Clone vault", ".flyover [role=alert]")),
          );
        pickIdentity(() => {
          if (scene === "vault-add-clone" || scene === "vault-create") return settled(ready);
          if (create) return submit("Create vault", ".flyover [role=alert]");
          if (scene === "vault-add-auto") {
            holdAddedOpen();
            return submit("Clone vault", ".flyover .v-steps");
          }
          submit("Clone vault", ".flyover .v-admins");
        });
      };
      const url = () => fill("Repository address", https ? URL_HTTPS : URL_SSH, afterUrl);
      if (create) fill("Vault name", "Platform team", url);
      else url();
    },
  };
}

function tab(section: VaultSection, then?: (ready: () => void) => void): Scene {
  return {
    focus: null,
    after: (ready) => {
      openVault("t1", section);
      when(".v-page .v-card, .v-page .vs-card", () => (then ? then(ready) : settled(ready)));
    },
  };
}

const ROW = (el: Element) => (el.textContent ?? "").startsWith("Platform team");
const click = (sel: string, label: string, then: () => void) =>
  when<HTMLElement>(sel, (b) => (b.click(), requestAnimationFrame(then)), text(label));
const rightClick = (el: Element) =>
  el.dispatchEvent(
    new MouseEvent("contextmenu", {
      bubbles: true,
      cancelable: true,
      clientX: 90,
      clientY: 640,
    }),
  );

/** Task 11b: the Hosts nav footer in each state (M3SyncStatus, M3SyncStates), its popover, menus and confirms, and
 * Settings › Vaults. */
function sync(scene: string): Scene {
  const foot = (then: (ready: () => void) => void): Scene => ({
    focus: null,
    after: (ready) => {
      if (scene === "sync-syncing") useSync.setState({ running: { t1: true } });
      // The footer shows the open vault's sync state (owner R2): the team vault is put in view.
      teamInView(() => when(".v-foot .v-sr, .v-foot .v-loud", () => then(ready), ROW));
    },
  });
  const done = (sel: string) => (ready: () => void) => when(sel, () => settled(ready));
  const POP = "[role=dialog][aria-label='Platform team sync']";
  if (scene === "sync-settings")
    return {
      focus: null,
      after: (ready) => {
        useUi.getState().openTool("tool:settings");
        click(".set-nav-item", "Vaults", () => when(".set-vt", () => settled(ready)));
      },
    };
  if (scene === "sync-popover") return foot((ready) => click(".v-foot .v-sr", "Platform team", () => done(POP)(ready)));
  if (scene === "sync-popover-history")
    return foot((ready) => click(".v-foot .v-lb", "What now?", () => done(POP)(ready)));
  if (scene === "sync-menu-row")
    return foot((ready) => when(".v-foot .v-sr", (el) => (rightClick(el), done("[role=menu]")(ready)), ROW));
  if (scene === "sync-menu-heading")
    // One vault in view (owner R1): the team's heading shows once the team vault is open.
    return foot((ready) => teamInView(() => when(".tree-vault", (el) => (rightClick(el), done("[role=menu]")(ready)))));
  if (scene === "sync-confirm-push")
    return foot((ready) =>
      click(".v-foot .v-lb", "What now?", () =>
        click(`${POP} button`, "Send my version", () => done("[role=dialog] h2")(ready)),
      ),
    );
  if (scene === "sync-conflict-resolve" || scene === "sync-conflict-only")
    return foot((ready) =>
      click(".v-foot .v-lb", "Resolve…", () =>
        when(".flyover .cf-sec", () => {
          if (scene === "sync-conflict-resolve") settled(ready);
          else click(".flyover .cf-show button", "Conflicts only", () => settled(ready));
        }),
      ),
    );
  if (scene === "sync-confirm-discard")
    return foot((ready) => click(".v-foot .v-lb", "Discard", () => done("[role=dialog] h2")(ready)));
  return foot(settled);
}

/** Task 12 (M3PersonalRemote2): A the Add a remote flyover, B the personal ⋯ menu, C the menu once a remote is set,
 * D the refused non-empty repository, and the Remove remote confirm. All from Settings › Vaults. */
function remote(scene: string): Scene {
  const P = (el: Element) => (el.getAttribute("aria-label") ?? "") === "More actions for Personal";
  const menuOpen = (then: () => void) => when<HTMLElement>(".set-vt button", (b) => (b.click(), then()), P);
  const addRemote = (then: () => void) =>
    menuOpen(() => click("[role=menuitem]", "Back up to a repository", () => fill("Repository address", URL_ME, then)));
  return {
    focus: null,
    after: (ready) => {
      useUi.getState().openTool("tool:settings");
      click(".set-nav-item", "Vaults", () =>
        when(".set-vt", () => {
          const done = (sel: string) => () => when(sel, () => settled(ready));
          if (scene === "remote-menu" || scene === "remote-menu-set") return menuOpen(done("[role=menu]"));
          if (scene === "remote-confirm")
            return menuOpen(() => click("[role=menuitem]", "Disconnect the repository", done("[role=dialog] h2")));
          if (scene === "remote-add") return addRemote(done(".flyover .v-chip"));
          addRemote(() => click(".flyover button", "Connect and send", done(".flyover [role=alert]")));
        }),
      );
    },
  };
}
const URL_ME = "git@git.example.com:you/hopkeel-personal.git";

/** Task 13 (M3Reencrypt): the re-encryption card in progress, done with its rotation list, and not pushed. */
function reencrypt(scene: string): Scene {
  const rotate = [
    ["prod-deploy", "SSH key"],
    ["db-admin", "password"],
    ["bastion-eu", "password"],
    ["ci-runner", "password"],
    ["grafana", "password"],
    ["s3-backup", "variable AWS_SECRET"],
    ["pager", "one-time code"],
    ["vpn", "proxy password"],
    ["jump-eu", "key passphrase"],
  ].map(([label = "", kind = ""], i) => ({ secret: `s${i}`, label, kind }));
  const phase: ReencryptEvent["phase"] =
    scene === "reencrypt-running"
      ? { phase: "running", done: 26, total: 42 }
      : scene === "reencrypt-done"
        ? { phase: "done", at: Math.floor(new Date(2026, 10, 20, 18, 4).getTime() / 1000) }
        : {
            phase: "failed",
            reason: "The repository moved on: Priya pushed 2 changes at 18:03. Nothing was lost.",
          };
  return members((ready) => {
    onReencrypt({
      vault_id: "t1",
      subject: "old-laptop",
      secrets: 42,
      people: 3,
      rotate,
      queued: false,
      recovered: false,
      kept_aside: false,
      phase,
    });
    when(".v-re", () => settled(ready));
  });
}

/** The Vault tab at Members & access, once its table is in. */
function members(then?: (ready: () => void) => void): Scene {
  return {
    focus: null,
    after: (ready) => {
      openVault("t1", "members");
      when(".m-t", () => (then ? then(ready) : settled(ready)));
    },
  };
}
const MORE = (el: Element) => (el.getAttribute("aria-label") ?? "") === "More actions for Marco";
const done = (sel: string, ready: () => void) => () => when(sel, () => settled(ready));

/** Task 16 (M3Review A–C): Vault › Changes (a personal vault: a team vault has none, review M3), its first card's ⋯ menu, the change's diff, and the same
 * list for a viewer of prod/. */
function review(scene: string): Scene {
  return {
    focus: null,
    after: (ready) => {
      openVault("v1", "changes");
      when(".ch-card", () => {
        if (scene === "review-menu")
          return when<HTMLElement>(
            ".ch-card button",
            (b) => (b.click(), done("[role=menu]", ready)()),
            (el) => (el.getAttribute("aria-label") ?? "").startsWith("More actions for 9c1e04a"),
          );
        if (scene === "review-diff") return click(".ch-card button", "View diff", done(".ch-kv", ready));
        settled(ready);
      });
    },
  };
}

/** Task 17 (M3Summaries A–B): the notices a sync posts, one per change group (the security-relevant count in amber);
 * and Vault › Activity deep-linked to the first group, outlined and focused. */
function summary(scene: string): Scene {
  if (scene === "summary-activity")
    return {
      focus: null,
      after: (ready) => {
        openVault("t1", "activity", ACTIVITY_LINK);
        when(".ac-card[aria-current]", () => settled(ready));
      },
    };
  return {
    focus: null,
    after: (ready) => {
      const ev = (groups: { short: string; text: string; security: number }[]) =>
        onSyncEvent({
          vault_id: "t1",
          state: { type: "UpToDate" },
          detail: "",
          action: null,
          attention: null,
          applied: groups.length,
          groups: groups.map((g) => ({ ...g, change: g.short + "2".repeat(33) })),
          at: Math.floor(Date.now() / 1000),
          review: "",
        });
      const age = (min: number, read: boolean) =>
        useNotices.setState((x) => ({
          items: x.items.map((i) => (i.at > Date.now() - 1000 ? { ...i, at: Date.now() - min * 60_000, read } : i)),
        }));
      useNotices.setState({ items: [] });
      ev([{ short: "5be0d17", text: "Marco added host staging/cache", security: 0 }]);
      age(50, true);
      ev([
        { short: "a41c9e2", text: "Priya changed 3 hosts in prod/", security: 2 },
        { short: "e03aa91", text: "Priya added host staging/worker", security: 0 },
      ]);
      age(6, false);
      when<HTMLElement>(".bell", (b) => (b.click(), when(".np", () => settled(ready))));
    },
  };
}

/** Task 14b (M3Members A–D, M3Invite 2a, 2b): the page for an admin and a member, a person's menu, Edit access, Add
 * person, the remove confirm, and Invite… before and after Create invite. */
function membersScene(scene: string): Scene {
  if (scene === "members-admin" || scene === "members-member") return members();
  // M3Rotation: Credentials to rotate, open and half done; Rotate now at its last step.
  if (scene === "members-rotate" || scene === "members-rotate-done")
    return members((ready) => when(".m-rot", () => settled(ready)));
  if (scene === "members-rotate-dialog")
    return members((ready) => when<HTMLButtonElement>(".m-rot-act", (b) => (b.click(), done(".m-rsl", ready)())));
  if (scene === "members-menu")
    return members((ready) => when<HTMLElement>(".m-t button", (b) => (b.click(), done("[role=menu]", ready)()), MORE));
  if (scene === "members-remove")
    return members((ready) =>
      when<HTMLElement>(
        ".m-t button",
        (b) => {
          b.click();
          click("[role=menuitem]", "Remove from vault", () => when(".m-rot", () => settled(ready)));
        },
        MORE,
      ),
    );
  if (scene === "members-add")
    return members((ready) => {
      requestEditor({ kind: "person", vaultId: "t1" });
      click(".flyover button", "Choose file", () => when(".flyover .m-kv", () => settled(ready)));
    });
  // Invite… and its created state.
  return members((ready) => {
    requestEditor({ kind: "invite", vaultId: "t1" });
    fill("Name", "Marco", () => {
      if (scene === "members-invite") return void requestAnimationFrame(() => settled(ready));
      when<HTMLButtonElement>(
        ".flyover button",
        (b) => (b.click(), done(scene.endsWith("-nearby") ? ".flyover .nb-spin" : ".flyover .m-code", ready)()),
        (b) => text("Create invite")(b) && !b.disabled,
      );
    });
  });
}

/** Task 14b (M3Invite 3a–3c): Join team vault pasted and checked, waiting, declined, and the admin key stop. */
function joinScene(scene: string): Scene {
  return {
    focus: null,
    after: (ready) => {
      // Task 15b (M3Nearby 5, and 2b's "ready" row on the requester): waiting, looking for the admin nearby.
      if (scene.startsWith("join-nearby")) {
        openJoin({ vaultId: "t1" });
        return when(".flyover .nb-spin", () => {
          if (scene === "join-nearby") return void settled(ready);
          emitNearby({ type: "Found", peers: 1 }, () => when(".flyover .nb-ok", () => settled(ready)));
        });
      }
      if (scene === "join-waiting" || scene === "join-declined") {
        openJoin({ vaultId: "t1" });
        return when(".flyover .j-steps", () => settled(ready));
      }
      // Owner screenshot 2026-12-05: the empty flyover at 467 px in a 1198×1391 window (footer hint, even edges, one
      // fill). The Keychain behind it: Hosts' own table squeezes at this width, an app-wide layout, not the flyover's.
      if (scene === "join-empty" || scene === "join-empty-380") {
        setActive(KEYCHAIN);
        useUi.setState({ flyoverWidth: scene === "join-empty" ? 467 : 380 });
        openJoin();
        return when(".flyover .j-text", () => settled(ready));
      }
      openJoin({ text: VISUAL_INVITE_TEXT });
      when(".flyover .j-valid", () =>
        click(".flyover [role=radio]", "Identity from the Keychain", () =>
          when<HTMLSelectElement>(".flyover select", (sel) => {
            Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")?.set?.call(sel, "i-git");
            sel.dispatchEvent(new Event("change", { bubbles: true }));
            requestAnimationFrame(() => {
              if (scene === "join-paste") return void settled(ready);
              click(".flyover button", "Join", done(".flyover .j-stop", ready));
            });
          }),
        ),
      );
    },
  };
}

const REQUEST: JoinEvent = {
  type: "Request",
  vault_id: "t1",
  vault_name: "Platform team",
  invite_id: "i1",
  request: {
    request_id: "r1",
    digest: "d1",
    name: "Marco",
    devices: [{ name: "marco-laptop", fingerprint: "SHA256:Pq6s Jd0w 3nLx Bv7r" }],
    recovery: "SHA256:Rc7v Hn2q 9pXe 4LmT",
  },
};

/** Task 15b (M3Nearby 4b): Marco's request arrives over the network while the invite is open; Done; its confirm. */
function approveNearby(): Scene {
  return members((ready) => {
    requestEditor({ kind: "invite", vaultId: "t1" });
    fill("Name", "Marco", () =>
      when<HTMLButtonElement>(
        ".flyover button",
        (b) => {
          b.click();
          when(".flyover .nb-spin", () =>
            emitNearby({ type: "Request", request_id: "r1" }, () =>
              click(".flyover button", "Done", () => approveScene("approve-confirm").after?.(ready)),
            ),
          );
        },
        (b) => text("Create invite")(b) && !b.disabled,
      ),
    );
  });
}

/** Task 14b (M3Invite 4, 4b): the approve item under Needs an answer, and its confirm. */
function approveScene(scene: string): Scene {
  if (scene === "approve-confirm-nearby") return approveNearby();
  return {
    focus: null,
    after: (ready) => {
      useUi.setState({ railOpen: false });
      when(".bell", (b: HTMLElement) => {
        onJoin(REQUEST);
        b.click();
        when(".np", () => {
          if (scene === "approve-item") return void settled(ready);
          click(".np button", "Approve…", done("[role=dialog] .j-ask", ready));
        });
      });
    },
  };
}

/** Task 14b (M3Invite 1): Settings › Devices › Share my keys…. */
function shareScene(): Scene {
  return {
    focus: null,
    after: (ready) => {
      useUi.getState().openTool("tool:settings");
      click(".set-nav-item", "Devices", () =>
        click(".set-page button", "Share my keys", () => when(".flyover .m-fp", () => settled(ready))),
      );
    },
  };
}

/** Task 19 (M3Signing): Settings › Security › Commit signing. */
function signing(scene: string): Scene | null {
  if (scene === "signing-security")
    return {
      focus: null,
      after: (ready) => {
        useUi.getState().openTool("tool:settings");
        when<HTMLButtonElement>(
          ".set-nav-item",
          (b) => {
            b.click();
            when<HTMLElement>(".cs-fp", (fp) => (fp.scrollIntoView({ block: "center" }), settled(ready)));
          },
          text("Security"),
        );
      },
    };
  return null;
}

export function vaultScene(scene: string): Scene | null {
  if (scene.startsWith("signing-")) return signing(scene);
  if (scene.startsWith("members-")) return membersScene(scene);
  // Board M3SimpleTeam (owner 2026-11-23): the minimal team vault. Members and a person's menu, Credentials to rotate,
  // Vault settings with Who can see what, and a vault made with folder access (read-only).
  if (scene === "simple-members") return members();
  if (scene === "simple-member-menu")
    return members((ready) => when<HTMLElement>(".m-t button", (b) => (b.click(), done("[role=menu]", ready)()), MORE));
  if (scene === "simple-rotate") return members((ready) => when(".m-rot", () => settled(ready)));
  if (scene === "simple-settings") return tab("settings");
  if (scene === "simple-folder-access") return tab("overview");
  if (scene.startsWith("join-")) return joinScene(scene);
  if (scene.startsWith("approve-")) return approveScene(scene);
  if (scene === "share-keys") return shareScene();
  // M3Invite 5, 5b: the link is taken when the window is ready; the confirm or the notice shows.
  if (scene === "link-connect")
    return { focus: null, after: (ready) => when("[role=dialog] .lk-target", () => settled(ready)) };
  if (scene === "link-nohost") return { focus: null, after: (ready) => when(".lk-note", () => settled(ready)) };
  if (scene.startsWith("sync-")) return sync(scene);
  if (scene.startsWith("remote-")) return remote(scene);
  if (scene.startsWith("reencrypt-")) return reencrypt(scene);
  if (scene === "hosts-team")
    return {
      focus: null,
      // One vault in view (owner R1): the team vault opens from the vault tab; its "All hosts" is the tree's only one.
      after: (ready) =>
        teamInView(() =>
          when<HTMLElement>(".tree-vault", () =>
            when<HTMLElement>("[role=treeitem]", (el) => (el.click(), settled(ready)), text("All hosts")),
          ),
        ),
    };
  if (scene.startsWith("review-")) return review(scene);
  if (scene.startsWith("summary-")) return summary(scene);
  if (scene.startsWith("vault-add") || scene.startsWith("vault-create")) return add(scene);
  if (scene === "vault-overview") return tab("overview");
  // FirstRunNotMember: a team vault that doesn't list this computer.
  if (scene === "vault-not-member") return tab("overview", (ready) => when(".fr-guide", () => settled(ready)));
  // FirstRunTour: the welcome, step 3 on the palette pill, and "You're set".
  if (scene.startsWith("vault-tour-"))
    return {
      focus: null,
      after: (ready) => {
        useTour.setState({ step: scene === "vault-tour-welcome" ? 0 : scene === "vault-tour-step" ? 3 : 7 });
        when(scene === "vault-tour-step" ? ".tour-spot" : ".tour-card", () => settled(ready));
      },
    };
  if (scene === "vault-settings-admin" || scene === "vault-settings-member") return tab("settings");
  if (scene === "vault-remove" || scene === "vault-remove-clean")
    return tab("settings", (ready) =>
      when<HTMLButtonElement>(
        ".vs-card button",
        (b) => (b.click(), when("[role=dialog] h2", () => settled(ready))),
        text("Remove from this computer"),
      ),
    );
  return null;
}
