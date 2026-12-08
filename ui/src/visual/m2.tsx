// Task V (P86): harness scenes for every new M2 screen, checked by scripts/visual-check.ts. Each scene sets up its
// store state before the shell paints, then `after` drives the real UI (clicks, keys, menus) once its tab is shown
// and calls `ready`. Dev-only, like the rest of src/visual.
import type { ChainProgressDto, RunState, TransferEvent } from "../bindings";
import { applyTransfer } from "../features/files/useSftp";
import { splitPane } from "../features/panes/panes";
import { unregisterRailCard } from "../features/rail/cards";
import { setHidden } from "../features/rail/prefs";
import { addView, setMax, togglePane } from "../features/sidepane/useSidePane";
import { setWhere } from "../extensions/prefs";
import { useRuns, type HostRun } from "../features/snippets/runs";
import { cancelReconnect } from "../state/reconnect";
import { setSetting } from "../state/tabs";
import { requestPaste } from "../features/terminal/pasteGuard";
import { rememberOs } from "../features/os/osCache";
import { notify, useNotices, type NoticeInput } from "../features/notify/store";
import { useSessions, type Session } from "../state/sessions";
import { markEditorGone, requestEditor, useUi } from "../state/ui";
import { toast as showToast } from "../app/toast";
import { useFinishedToast } from "../features/session/finished";

type Scene = { focus: string | null; after?: (ready: () => void) => void };

const st = () => useSessions.getState();
const up = (id: string, labels: string[]) =>
  labels.forEach((label, hop_index) =>
    st().applyEvent(id, { type: "Progress", data: { hop_index, label, state: { type: "Up" } } }),
  );
const hop = (id: string, hop_index: number, label: string, state: ChainProgressDto["state"]) =>
  st().applyEvent(id, { type: "Progress", data: { hop_index, label, state } });

/** Names what a scene is waiting for, so the runner's NOT READY line can say it (main.tsx's `ready` clears it). */
const waiting = (what: string) => void (document.documentElement.dataset.visualWaiting = what);
/** Runs `then` with the first element matching `sel` (and `pick`), once it exists. */
function when<T extends Element>(sel: string, then: (el: T) => void, pick: (el: T) => boolean = () => true): void {
  const el = [...document.querySelectorAll<T>(sel)].find(pick);
  if (el) return then(el);
  waiting(sel);
  requestAnimationFrame(() => when(sel, then, pick));
}
const text = (t: string) => (el: Element) => (el.textContent ?? "").trim().startsWith(t);
/** Types into a React-controlled input. */
function type(input: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}
const press = (el: Element, key: string, ctrlKey = false) =>
  el.dispatchEvent(new KeyboardEvent("keydown", { key, ctrlKey, bubbles: true, cancelable: true }));
function rightClick(el: Element, x?: number, y?: number) {
  const r = el.getBoundingClientRect();
  const at = { clientX: x ?? r.left + 20, clientY: y ?? r.top + r.height / 2 };
  el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, ...at }));
}
/** Opens a tool tab, retrying until the shell shows it (its opener mounts in an effect), as main.tsx's openSettings. */
function tool(id: "tool:keychain" | "tool:run" | "tool:settings", then: () => void): void {
  // Selected, not only there: Keychain is a fixed tab, present before it is opened.
  if (document.getElementById(`tab-${id}`)?.getAttribute("aria-selected") === "true") return then();
  useUi.getState().openTool(id);
  requestAnimationFrame(() => tool(id, then));
}
/** A frame later, then ready: lets the last state change paint. */
const settled = (ready: () => void) => requestAnimationFrame(() => requestAnimationFrame(ready));

// ── New view: a `.mono` field in a dialog ──
function newView(): Scene {
  return {
    focus: null,
    after: (ready) =>
      when<HTMLButtonElement>(
        "button",
        (b) => {
          b.click();
          when<HTMLInputElement>(".dlg input.mono", (input) => {
            // The dialog field rule once reset `.mono` to the page font; fail the scene (THROWN) if it comes back.
            const font = getComputedStyle(input).fontFamily;
            if (!font.startsWith('"JetBrains Mono"')) throw new Error(`.dlg input.mono has font ${font}`);
            settled(ready);
          });
        },
        text("New view"),
      ),
  };
}

/** Hosts › Import: "In <vault>" in the dialog's buttons row. */
function importDialog(): Scene {
  return {
    focus: null,
    after: (ready) =>
      when<HTMLButtonElement>(
        "button",
        (b) => (b.click(), when(".dlg .saved-in", () => settled(ready))),
        (b) => (b.textContent ?? "").trim() === "Import",
      ),
  };
}

// ── Flyover ────────────────────────────────────────────────────────────────────────────────────────────────────
function flyover(scene: string): Scene {
  if (scene === "flyover-saving") return flyoverSaving();
  if (scene === "flyover-new-min") useUi.setState({ flyoverWidth: 380 });
  if (scene === "flyover-new" || scene === "flyover-new-min")
    return {
      focus: null,
      after: (ready) => (requestEditor({ kind: "host", id: null, folder: [] }), when(".flyover", () => settled(ready))),
    };
  // Edit db-1 over its own terminal; at Tunnels, or dirtied (the label typed over) for the banner and the discard ask.
  const id = st().open({ hostId: "h-db-1" }, "db-1");
  up(id, ["bastion-eu", "db-1"]);
  useUi.setState({ railOpen: false });
  const tunnels = scene === "flyover-tunnels";
  return {
    focus: id,
    after: (ready) => {
      requestEditor({ kind: "host", id: "h-db-1", folder: [], ...(tunnels ? { section: "tunnels" as const } : {}) });
      if (tunnels) return when(".tun-item", () => settled(ready));
      when<HTMLInputElement>(
        ".flyover input",
        (input) => {
          type(input, "db-1-primary");
          requestAnimationFrame(() => {
            if (scene === "flyover-gone") markEditorGone("This host was moved to prod/archive");
            else requestEditor(null); // dirty: asks Discard your changes…?
            settled(ready);
          });
        },
        (el) => el.type === "text" && el.value === "db-1",
      );
    },
  };
}

// ── Connect: lost, reconnecting, gave up; alone or beside a live pane ─────────────────────────────────────────
function connect(scene: string): Scene {
  useUi.setState({ railOpen: false });
  const id = st().open({ hostId: "h-prod-db" }, "prod-db");
  up(id, ["bastion-eu", "db-jump", "prod-db"]);
  st().markUp(id, "b1");
  if (scene.endsWith("-split") || scene.endsWith("-stacked")) {
    const dir = scene.endsWith("-stacked") ? "column" : "row";
    const sib = splitPane(id, dir, { hostId: "h-staging" }, "staging-web");
    up(sib, ["jump-stg", "staging-web"]);
    st().markUp(sib, "b2");
  }
  const mode = scene.replace(/^connect-/, "").replace(/-(split|stacked)$/, "");
  return {
    focus: id,
    after: (ready) => {
      // db-jump (hop 1) drops; the scheduled try is replaced by a fixed one so the shot does not race the timer.
      st().applyEvent(id, { type: "Closed", data: { reason: "hop db-jump disconnected", hop: 1 } });
      cancelReconnect(id);
      if (mode === "lost") st().setRetry(id, { n: 3, at: Date.now() + 8000 });
      else if (mode === "retry") {
        st().reconnect(id); // manual: the run is cancelled, then the try number is set back for the shot
        st().setRetry(id, { n: 3, at: Date.now() });
        hop(id, 0, "bastion-eu", { type: "Up" });
        hop(id, 1, "db-jump", { type: "Authenticating" });
      } else {
        useSessions.setState((s) => {
          const x = s.sessions[id] as Session;
          const progress = [
            { hop_index: 0, label: "bastion-eu", state: { type: "Up" } },
            { hop_index: 1, label: "db-jump", state: { type: "Failed", data: "connection refused (10.0.1.4:22)" } },
          ] as const;
          const gave = { ...x, progress: [...progress], error: { kind: "Io", message: "connection refused" } };
          return { sessions: { ...s.sessions, [id]: { ...gave, attempt: 6, retry: { n: 6, at: 0 } } as Session } };
        });
      }
      when(".co[data-mode]", () => settled(ready));
    },
  };
}

// ── Files: the transfer strip with every row state ────────────────────────────────────────────────────────────
function transfers(scene: string): Scene {
  useUi.setState({ railOpen: false });
  const id = st().open({ hostId: "h-prod-db" }, "prod-db");
  up(id, ["bastion-eu", "db-jump", "prod-db"]);
  const ctx = { tabId: id, hostId: "h-prod-db", backendId: null, route: null };
  togglePane(ctx);
  addView(ctx, "core.files");
  const t = (xid: string, label: string, state: TransferEvent["state"], dir: "Up" | "Down" = "Up") =>
    applyTransfer(
      id,
      xid === "x6" ? "b2" : "b1",
      { id: xid, label, dir, state },
      "/srv/app/releases",
      "deploy@prod-db",
    );
  const run = (done1: number, done2: number) => {
    t("x1", "app.4f1c.js", { type: "Running", data: { done: done1, total: 812_000 } });
    t("x2", "assets/ (38 files)", { type: "Running", data: { done: done2, total: 6_200_000 } });
  };
  run(203_000, 640_000);
  t("x3", "node_modules.tar.gz", { type: "Running", data: { done: 18_400_000, total: 52_000_000 } });
  t("x3", "node_modules.tar.gz", { type: "Paused" });
  t("x4", "logs/access.log.gz", { type: "Queued" }, "Down");
  // A conflict asks at once (a modal over the strip), so only "xfer" has one; the strip scenes queue a row instead.
  if (scene === "xfer")
    t("x5", "current", { type: "Conflict", data: { name: "current", existing_size: 10, existing_mtime: null } });
  else t("x5", "backups/db-dump.sql.gz", { type: "Queued" }, "Down");
  t("x6", "config/app.toml", { type: "Failed", data: "Permission denied: /srv/app/releases/config/app.toml" });
  const done = (xid: string, label: string, skipped: string[] = []) =>
    t(xid, label, { type: "Done", data: { skipped } });
  done("x7", "deploy.sh");
  done("x8", "release-notes.md");
  done("x9", "static/ (212 files)", ["static/latest: a symlink, not followed", "static/run/app.sock: a special file"]);
  done("x10", "favicon.ico");
  done("x11", "robots.txt");
  return {
    focus: id,
    after: (ready) =>
      when(".fv-transfers", () => {
        // A second sample a moment later gives the running rows their speed.
        setTimeout(() => {
          run(503_000, 1_240_000);
          if (scene === "xfer-strip") when<HTMLButtonElement>(".fv-disc", (b) => b.click());
          if (scene === "xfer-cancel") when<HTMLButtonElement>(".fv-thead .btn", (b) => b.click());
          settled(ready);
        }, 400);
      }),
  };
}

// ── Keychain › Keys: inline rename, the ⋯ menu, key steps ─────────────────────────────────────────────────────
/** Keychain › Keys with ops-2024's detail open. */
const openKey = (then: () => void) =>
  tool("tool:keychain", () =>
    when<HTMLElement>("#kc-keys", (tab) => {
      tab.click();
      when<HTMLElement>('tr[aria-label="ops-2024"]', (row) => {
        row.click();
        when(".rn", then);
      });
    }),
  );

function keys(scene: string): Scene {
  return {
    focus: null,
    after: (ready) =>
      openKey(() => {
        if (scene === "keys-rename" || scene === "keys-rename-hover") return settled(ready);
        if (scene === "keys-menu")
          return when<HTMLButtonElement>('[aria-label="More actions for key ops-2024"]', (b) => {
            b.click();
            when(".menu", () => settled(ready));
          });
        when<HTMLButtonElement>(".rn", (rn) => rn.click());
        when<HTMLInputElement>(".rn-in", (input) => {
          if (scene === "keys-rename-edit") return settled(ready);
          type(input, "deploy-ed25519");
          press(input, "Enter");
          return when(".rn-err", () => settled(ready));
        });
      }),
  };
}

/** Install on hosts…: one host still going, one done, one failed (the mocked install_key's steps). */
function keySteps(): Scene {
  return {
    focus: null,
    after: (ready) =>
      openKey(() =>
        when<HTMLButtonElement>(
          ".detail .btn",
          (b) => {
            b.click();
            when(".key-hosts input", () => {
              [...document.querySelectorAll<HTMLInputElement>(".key-hosts input")]
                .slice(0, 3)
                .forEach((x) => x.click());
              when<HTMLButtonElement>(
                ".dlg .btn-primary",
                (go) => {
                  go.click();
                  when(".status-cell", () => settled(ready));
                },
                (go) => !go.disabled,
              );
            });
          },
          text("Install on hosts"),
        ),
      ),
  };
}

// ── Hosts: Cut (dimmed) and the menus that offer Paste; the copied line; a refused paste ─────────────────────
function clip(scene: string): Scene {
  const row = (label: string) => `[role=row][aria-label^="${label},"]`;
  // A tree item's text is its chevron (▾), its name and its count.
  const folder = (name: string) => (el: Element) => (el.textContent ?? "").replace(/^\W+|\d+$/g, "").trim() === name;
  return {
    focus: null,
    after: (ready) =>
      when<HTMLElement>(row("prod-db-replica"), (r) => {
        if (scene === "clip-refused")
          return when<HTMLElement>(
            "[role=treeitem]",
            (prod) => {
              press(prod, "x", true);
              // A frame later: the folder's handler must see the cut.
              requestAnimationFrame(() =>
                when<HTMLElement>(
                  "[role=treeitem]",
                  (db) => {
                    press(db, "v", true);
                    when("[role=alert]", () => settled(ready));
                  },
                  folder("databases"),
                ),
              );
            },
            folder("prod"),
          );
        r.click();
        press(r, scene === "clip-status" ? "c" : "x", true);
        requestAnimationFrame(() => {
          if (scene === "clip-status") {
            settled(ready);
            return;
          }
          if (scene === "clip-folder") when("[role=treeitem]", (f) => rightClick(f), folder("lab"));
          else if (scene === "clip-host") when(row("edge-switch"), (h) => rightClick(h));
          else if (scene === "clip-host-over-menu")
            // f2: with a row's ⋯ menu open, a right-click on another row goes where the pointer hit-tests (an open
            // menu's backdrop, if any), then exactly one menu shows, at the pointer.
            when<HTMLElement>(`${row("edge-switch")} .ibtn`, (more) => {
              more.click();
              when(".menu", () =>
                when<HTMLElement>(row("prod-db-replica"), (other) => {
                  const box = other.getBoundingClientRect();
                  const [x, y] = [box.left + 60, box.top + box.height / 2];
                  const hit = document.elementFromPoint(x, y) ?? other;
                  hit.dispatchEvent(
                    new PointerEvent("pointerdown", { bubbles: true, button: 2, clientX: x, clientY: y }),
                  );
                  rightClick(hit, x, y);
                  requestAnimationFrame(() => when(".menu[data-open]", () => settled(ready)));
                }),
              );
            });
          else
            when("nav.tree", (n) =>
              rightClick(n, n.getBoundingClientRect().left + 40, n.getBoundingClientRect().bottom - 120),
            );
          when(".menu", () => settled(ready));
        });
      }),
  };
}

// ── The Run tab's status cells ────────────────────────────────────────────────────────────────────────────────
function runTab(): Scene {
  const h = (hostId: string, label: string, state: RunState): HostRun => ({ hostId, label, state, warning: null });
  useRuns.setState({
    runs: [
      {
        key: 1,
        runId: "r1",
        command: "sudo systemctl restart app && journalctl -u app -n 20 --no-pager",
        error: null,
        hosts: [
          h("h-prod-db", "prod-db", { type: "Running", data: { warning: null } }),
          h("h-replica", "prod-db-replica", {
            type: "Done",
            data: { exit: 0, signal: null, output: "ok\n", truncated: false },
          }),
          h("h-staging", "staging-web", { type: "Failed", data: "connection refused (10.2.0.8:22)" }),
          h("h-edge", "edge-switch", {
            type: "Done",
            data: { exit: 3, signal: null, output: "unit app.service not found\n", truncated: false },
          }),
        ],
      },
    ],
  });
  return { focus: null, after: (ready) => tool("tool:run", () => when(".status-cell", () => settled(ready))) };
}

// ── Hosts: an 80-character host name ──────────────────────────────────────────────────────────────────────
function longName(): Scene {
  return { focus: null, after: (ready) => when('[role=row][aria-label^="analytics-warehouse"]', () => settled(ready)) };
}

// ── A folder open in the list: its subfolders first (folder rows), then its hosts (owner-fixes-1) ──────────────
const treeNamed = (name: string) => (el: Element) => (el.textContent ?? "").replace(/^\W+|\d+$/g, "").trim() === name;
function subfolders(scene: string): Scene {
  const grid = scene.endsWith("-grid");
  // The folder first, until its rows show; then, for the grid, Grid, pressed again on any frame the list is not a
  // grid (whatever order the list's remount and the press land in), until its tile shows.
  const toGrid = (ready: () => void): void => {
    if (document.querySelector('.tile[aria-label^="databases, folder"]')) {
      settled(ready);
      return;
    }
    if (!document.querySelector(".ht-grid")) document.querySelector<HTMLElement>('button[aria-label="Grid"]')?.click();
    waiting("the databases folder tile");
    requestAnimationFrame(() => toGrid(ready));
  };
  return {
    focus: null,
    after: (ready) =>
      when<HTMLElement>(
        "[role=treeitem]",
        (f) => (f.click(), when('tr[aria-label^="databases, folder"]', () => (grid ? toGrid(ready) : settled(ready)))),
        treeNamed("prod"),
      ),
  };
}

/** Runs `then` after `n` frames. */
const frames = (n: number, then: () => void): void =>
  void (n ? requestAnimationFrame(() => frames(n - 1, then)) : then());
// ── Bug 1 guard (owner-fixes-1): the selected folder › right-click › Rename keeps its field open and focused once the
// menu has closed. A quick click as a mouse gives it (press and release in one go); ready only if the field has focus.
function renameFromMenu(): Scene {
  const tap = (el: Element) => {
    const at = { bubbles: true, cancelable: true, button: 0, pointerType: "mouse", isPrimary: true };
    el.dispatchEvent(new PointerEvent("pointerdown", at));
    el.dispatchEvent(new MouseEvent("mousedown", at));
    el.dispatchEvent(new PointerEvent("pointerup", at));
    el.dispatchEvent(new MouseEvent("mouseup", at));
    (el as HTMLElement).click(); // why: a menu item is an HTMLElement; click() is the trusted path's last step
  };
  return {
    focus: null,
    after: (ready) =>
      when<HTMLElement>(
        "[role=treeitem]",
        (f) => {
          f.click();
          f.focus();
          rightClick(f);
          when<HTMLElement>(
            ".menu[data-open] [role=menuitem]",
            (item) =>
              frames(3, () => {
                tap(item);
                // The popup stays mounted through its exit transition, and the focus it would steal back comes as it
                // unmounts: wait for it to be gone, then a few frames more, and only then look.
                const gone = () =>
                  document.querySelector('[role="menu"]')
                    ? requestAnimationFrame(gone)
                    : frames(5, () => {
                        waiting("the Folder name field, focused, after the menu unmounted");
                        if (document.activeElement?.getAttribute("aria-label") === "Folder name") settled(ready);
                      });
                gone();
              }),
            text("Rename"),
          );
        },
        treeNamed("lab"),
      ),
  };
}

// ── Fields (f3): inputs and selects side by side under each screen's own field rules ───────────────────────────
function fields(): Scene {
  // Each row: the wrapper classes a screen puts around its fields, then an input, a select and an input.
  const rows: [string, string][] = [
    ["flyover", "editor"],
    ["dlg", "editor"],
    ["tun-new", "tun-field"],
    ["set-page", "ext-field"],
  ];
  return {
    focus: null,
    after: (ready) => {
      const form = document.createElement("form");
      form.setAttribute("aria-label", "Field heights");
      form.style.cssText =
        "position:fixed;left:24px;top:64px;z-index:5;display:flex;flex-direction:column;gap:12px;padding:16px;" +
        "background:var(--surface);border:1px solid var(--border)";
      for (const [outer, inner] of rows) {
        const wrap = document.createElement("div");
        wrap.className = outer;
        wrap.style.cssText = "position:static;display:block;width:auto;height:auto;inset:auto;transform:none";
        const row = document.createElement("div");
        row.className = inner;
        row.style.cssText = "display:flex;flex-direction:row;gap:8px;align-items:center";
        const cls = inner === "ext-field" ? "ext-inp" : "";
        const input = (v: string) => Object.assign(document.createElement("input"), { value: v, className: cls });
        const select = document.createElement("select");
        select.className = cls;
        select.append(Object.assign(document.createElement("option"), { textContent: `${outer} select` }));
        row.append(input("host"), select, input("22"));
        wrap.append(row);
        form.append(wrap);
      }
      document.body.append(form);
      settled(ready);
    },
  };
}

// ── Toasts (P92): the terminal's and Settings' status toasts, on whole pixels at any window size ────────────────
function toasts(): Scene {
  const id = st().open({ hostId: "h-db-1" }, "db-1");
  up(id, ["bastion-eu", "db-1"]);
  return {
    focus: id,
    after: (ready) =>
      when(".tv-body", (body) => {
        // The real elements' classes; their text is what each screen says.
        const toast = (cls: string, say: string) =>
          Object.assign(document.createElement("div"), {
            className: `${cls} toast`,
            role: "status",
            textContent: say,
          });
        body.append(toast("tv-toast", "Copied 42 characters"));
        document.body.append(toast("set-toast", "Passphrase changed"));
        settled(ready);
      }),
  };
}

// ── Save feedback (board UsabilitySaveFeedback): the host editor's Save while save_host never settles (ipc.ts) ──
function flyoverSaving(): Scene {
  return {
    focus: null,
    after: (ready) => {
      requestEditor({ kind: "host", id: "h-db-1", folder: [] });
      when<HTMLButtonElement>(
        ".flyover button[type=submit]",
        (b) => (b.click(), when(".flyover button[disabled]", () => settled(ready), text("Saving…"))),
        text("Save"),
      );
    },
  };
}

/** The toast host, bottom right: the finished toast above two save toasts and a failure, newest at the bottom. The
 * scene is shot well inside the 4 s a success stays. */
function saveToasts(): Scene {
  useFinishedToast.setState({
    toast: { notice: "n", tab: "gone", pane: "gone", title: "Finished on gpu-nyc2", body: "", place: "gpu-nyc2" },
  });
  showToast("Saved web-1");
  showToast("Moved web-2 to databases");
  showToast("Couldn't delete web-3: vault was written by a newer version and is read-only", true);
  return { focus: null, after: (ready) => when(".save-toast", () => settled(ready)) };
}

// ── Tab overflow (Task O): 14 session tabs in the real title bar, the active one late; +N holds the rest, among them
// the PROD and STG hosts, one running a program (their rows show the env tag and program) ───────────────────────────
function tabsOverflow(scene: string): Scene {
  const web = (i: number) => st().open({ quick: `deploy@web-${i}` }, `web-${String(i).padStart(2, "0")}`);
  const ids = [1, 2, 3, 4, 5, 6, 7].map(web);
  const stg = st().open({ hostId: "h-staging" }, "staging-web");
  ids.push(stg, st().open({ hostId: "h-replica" }, "db-replica"), st().open({ hostId: "h-edge" }, "edge-switch"));
  ids.push(web(8), web(9), st().open({ hostId: "h-prod-db" }, "prod-db"), web(10));
  ids.forEach((id) => up(id, ["bastion-eu"]));
  st().setOscTitle(stg, "tail -f /var/log/nginx/access.log");
  st().setPinned(ids[0] ?? "", true);
  const focus = ids[11] ?? null;
  return {
    focus,
    after: (ready) =>
      when<HTMLButtonElement>(".tov-more", (more) => {
        if (scene === "tabs-overflow-menu") more.click();
        when(scene === "tabs-overflow-menu" ? ".tov-menu" : ".tov-more", () => settled(ready));
      }),
  };
}

// ── A-09 (Task M): a right-click's context menu on a host row, a folder, a key row, a Files row and a rail card ─────
function menus(scene: string): Scene {
  const open = (
    sel: string,
    then: (el: HTMLElement) => void = (el) => rightClick(el),
    pick?: (el: HTMLElement) => boolean,
  ) => when<HTMLElement>(sel, then, pick);
  const shown = (ready: () => void, sel = ".menu") => when(`${sel}[data-open]`, () => settled(ready));
  if (scene === "menu-file") {
    useUi.setState({ railOpen: false });
    const id = st().open({ hostId: "h-prod-db" }, "prod-db");
    up(id, ["bastion-eu", "db-jump", "prod-db"]);
    const ctx = { tabId: id, hostId: "h-prod-db", backendId: null, route: null };
    togglePane(ctx);
    addView(ctx, "core.files");
    return {
      focus: id,
      after: (ready) =>
        open(
          ".fv-row:not(.fv-headrow)",
          (r) => (rightClick(r, r.getBoundingClientRect().left + 60), shown(ready, ".rcard-menu")),
        ),
    };
  }
  if (scene === "menu-key")
    return {
      focus: null,
      after: (ready) =>
        openKey(() =>
          open('tr[aria-label="ops-2024"]', (r) => (rightClick(r, r.getBoundingClientRect().left + 80), shown(ready))),
        ),
    };
  const row = '[role=row][aria-label^="prod-db-replica,"]';
  return {
    focus: null,
    after: (ready) =>
      open(row, (r) => {
        if (scene === "menu-host") return (rightClick(r, r.getBoundingClientRect().left + 120), shown(ready));
        if (scene === "menu-folder")
          return open(
            "[role=treeitem]",
            (f) => (rightClick(f), shown(ready)),
            (el) => (el.textContent ?? "").replace(/^\W+|\d+$/g, "").trim() === "lab",
          );
        // menu-card: the row's host fills the rail; its Host card's header takes the right-click.
        r.click();
        open(".rcard-head", (h) => (rightClick(h, h.getBoundingClientRect().left + 40), shown(ready, ".rcard-menu")));
      }),
  };
}

// ── Task E: the host editor's Environment, Route, Tunnels and one-time-code note, at 480 and 380 px ─────────────
function click(sel: string, pick: (el: HTMLElement) => boolean, then: () => void) {
  when<HTMLElement>(sel, (el) => (el.click(), requestAnimationFrame(then)), pick);
}
const named = (label: string) => (el: Element) => el.getAttribute("aria-label") === label;
function editors(scene: string): Scene {
  useUi.setState({ railOpen: false, flyoverWidth: scene.endsWith("-380") ? 380 : 480 });
  const id = st().open({ hostId: "h-db-1" }, "db-1");
  up(id, ["bastion-eu", "db-1"]);
  const what = scene.replace(/^ed-/, "").replace(/-380$/, "");
  /** Scrolls `sel` to the top of the flyover, then a frame later is ready. */
  const show = (sel: string, ready: () => void) =>
    when(sel, (el) => (el.scrollIntoView({ block: "start" }), settled(ready)));
  const tunnel = (kind: string, fill: [string, string][], ready: () => void, save = false) =>
    click(".ibtn", named("Add tunnel"), () => {
      click("[role=radio]", text(kind), () => {
        fill.forEach(([label, v]) =>
          when<HTMLInputElement>(
            ".tun-field input",
            (i) => type(i, v),
            (i) => i.closest(".tun-field")?.textContent?.startsWith(label) ?? false,
          ),
        );
        requestAnimationFrame(() => {
          if (save) when<HTMLElement>(".tun-new .btn", (b) => b.click(), text("Save and start"));
          show(".tun-new", ready);
        });
      });
    });
  return {
    focus: id,
    after: (ready) => {
      requestEditor({ kind: "host", id: "h-db-1", folder: [] });
      if (what === "env-table") return when(".env-sv input", () => show(".env-sec", ready));
      if (what === "env-dialog")
        return when(".env-sv input", () =>
          click(".env-foot .btn", text("Paste .env"), () =>
            when<HTMLTextAreaElement>(".env-paste textarea", (t) => {
              Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(
                t,
                "PGHOST=10.0.4.21\nPGPORT=5433\nAPI_TOKEN=t0k\nexport LOG_LEVEL=debug\n9BAD=x",
              );
              t.dispatchEvent(new Event("input", { bubbles: true }));
              when(".env-badlines", () => settled(ready));
            }),
          ),
        );
      if (what === "env-paste")
        return click(".env-foot .btn", text("Add variable"), () =>
          when<HTMLInputElement>(
            ".env-row input",
            (i) => {
              const data = new DataTransfer();
              data.setData("text/plain", "PGDATABASE=app\nPGUSER=readonly\nPGPASSWORD=hunter2\nPGSSLMODE=require");
              i.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
              when(".env-note:not(:empty)", () => show(".env-sec", ready));
            },
            named("Name, row 2"),
          ),
        );
      if (what === "route-steps") return when(".route-grip", () => show(".route", ready));
      if (what === "route-inherited")
        return when(".route-steps[data-inh=true] .route-step", () => show(".route", ready));
      if (what === "tunnel-local") return tunnel("Local", [["Forward to", "db.internal:5432"]], ready);
      if (what === "tunnel-remote")
        return tunnel(
          "Remote",
          [
            ["Listen on", "127.0.0.1:8080"],
            ["Forward to", "[::1]:3000"],
          ],
          ready,
        );
      if (what === "tunnel-socks") return tunnel("SOCKS", [], ready);
      if (what === "tunnel-error") return tunnel("Local", [["Forward to", "db.internal:70000"]], ready, true);
      // totp-tip: the runner moves a real pointer over the info button, which opens its tooltip.
      when<HTMLButtonElement>(".info-tip", (b) => (b.scrollIntoView({ block: "center" }), settled(ready)));
    },
  };
}

// ── Task L: Host Stats and Docker on the local tab ("This device"), rows answered by visual/ipc.ts ─────────────
function localTab(scene: string): Scene {
  const id = st().open({ local: true });
  // Processes and Containers are hidden by default; shown here so every card this task brings is in the shot.
  // Docker keeps its default where-it-runs (hosts tagged #docker): the local tab runs it anyway.
  setHidden(["hoststats.processes", "docker.containers"], false);
  // The harness's stand-in Processes card (visual/main.tsx) would sit beside the real one.
  unregisterRailCard("stats.processes");
  useUi.setState({ railOpen: true });
  const docker = scene !== "local-tab-stats";
  if (docker) {
    const ctx = { tabId: id, hostId: null, backendId: null, route: null };
    togglePane(ctx);
    addView(ctx, "docker.containers");
  }
  const wait =
    scene === "local-tab-stats"
      ? text("Processes")
      : scene === "local-tab-docker"
        ? text("app-api-1")
        : scene === "local-tab-docker-missing"
          ? text("Docker isn't installed")
          : text("Can't reach Docker");
  const sel = scene === "local-tab-stats" ? ".rcard-head" : scene === "local-tab-docker" ? ".dk *" : "p";
  return {
    focus: id,
    after: (ready) =>
      // The probe's numbers are in (a card summary ends in %), and the scene's own state is drawn.
      when(
        ".rcard-sum",
        () => when(sel, () => settled(ready), wait),
        (el) => /%$/.test(el.textContent ?? ""),
      ),
  };
}

// ── Task K: Settings › General's keyboard shortcuts, the page scrolled (not the window) to the list ─────────────────
function settingsKeys(): Scene {
  return {
    focus: null,
    after: (ready) =>
      tool("tool:settings", () =>
        when(".set-keys", (t) => {
          const page = t.closest(".set-page");
          if (page) page.scrollTop = page.scrollHeight;
          settled(ready);
        }),
      ),
  };
}

// ── Task K: the palette grown out of the title-bar pill, over db-1's terminal (Browse files names it); at rest, and
// (palette-mid) caught mid-growth by the runner ──────────────────────────────────────────────────────────────────
function palette(scene: string): Scene {
  const id = st().open({ hostId: "h-db-1" }, "db-1");
  up(id, ["bastion-eu", "db-1"]);
  st().markUp(id, "backend-palette"); // up with a route, so Browse files can act on it
  // Two frames after opening, every finite animation is held at the board's 90 ms frame.
  const hold = (ready: () => void) =>
    settled(() => {
      for (const a of document.getAnimations())
        if (a.effect?.getTiming().iterations !== Infinity) {
          a.pause();
          a.currentTime = 90;
        }
      ready();
    });
  return {
    focus: id,
    after: (ready) =>
      when(".cmd-pill", () => {
        press(document.body, "k", true);
        if (scene === "palette-mid") return when(".palette", () => hold(ready));
        when<HTMLInputElement>(".palette input", (input) => {
          type(input, "browse");
          settled(ready);
        });
      }),
  };
}

// ── Task D (P104): Docker's Images list, remote (prod-db) and on This device, its two confirms, and an empty list ──
function images(scene: string): Scene {
  const local = scene === "images-local";
  let id: string;
  if (local) id = st().open({ local: true });
  else {
    // The board's host; Docker runs on every host here (its default is hosts tagged #docker).
    setWhere("docker", { mode: "all" });
    id = st().open({ hostId: "h-prod-db" }, "prod-db");
    up(id, ["bastion-eu", "db-jump", "prod-db"]);
  }
  useUi.setState({ railOpen: false });
  const ctx = { tabId: id, hostId: local ? null : "h-prod-db", backendId: null, route: null };
  togglePane(ctx);
  addView(ctx, "docker.containers");
  // The host strip (with Clean up) shows only in the maximized view.
  if (scene === "images-cleanup") setMax(id, "docker.containers");
  /** `when` on the Images tab: Images is clicked again whenever it is not pressed, so a remount of the Docker region
   * (which resets it to Containers) can't leave the scene waiting for a list that never shows. */
  const onImages = <T extends Element>(sel: string, then: (el: T) => void, pick: (el: T) => boolean = () => true) => {
    const b = [...document.querySelectorAll<HTMLButtonElement>(".dk-listbar .seg button")].find(text("Images"));
    const on = b?.getAttribute("aria-pressed") === "true";
    if (b && !on) b.click();
    const el = on ? [...document.querySelectorAll<T>(sel)].find(pick) : undefined;
    if (el) return then(el);
    waiting(`${sel} on the Images tab`);
    requestAnimationFrame(() => onImages(sel, then, pick));
  };
  return {
    focus: id,
    after: (ready) => {
      if (scene === "images-empty") return onImages(".dk-msg", () => settled(ready), text("No images"));
      onImages(
        ".dk-itr",
        (row) => {
          if (scene === "images-rm") {
            rightClick(row);
            return when<HTMLElement>(
              "[role=menuitem]",
              (mi) => (mi.click(), when(".dlg-actions", () => settled(ready))),
              text("Remove…"),
            );
          }
          // The host strip's Clean up menu: each kind's size in a right-hand column.
          if (scene === "images-cleanup")
            return when<HTMLButtonElement>(".dk-cleanup", (b) => (b.click(), when(".dk-menu", () => settled(ready))));
          if (scene === "images-prune")
            return when<HTMLButtonElement>(
              ".dk-listbar .sp-btn",
              (b) => (b.click(), when(".dk-preview li", () => settled(ready))),
              text("Remove unused"),
            );
          settled(ready);
        },
        scene === "images-rm" ? text("ghcr.io/acme/api:1.41.2") : undefined,
      );
    },
  };
}

// ── Task D (P105): the Disk usage card on the local tab's rail, normal, warn and critical, with 1 and 5 mounts ─────
function disk(): Scene {
  const id = st().open({ local: true });
  useUi.setState({ railOpen: true });
  return { focus: id, after: (ready) => when(".hs-disk .hs-bar", () => settled(ready)) };
}

// ── Task T: the multi-line paste warning (normal and PROD), the terminal's text menu, Settings › Terminal ───────────
const PASTED = [
  "cd /srv/app",
  "git pull --ff-only",
  "\x1b[31mnpm ci\x1b[0m",
  "npm run build",
  "systemctl restart app",
  "journalctl -u app -n 50",
  "curl -fsS localhost:8080/health",
].join("\n");
function terminal(scene: string): Scene {
  if (scene === "settings-terminal") {
    setSetting({ pasteSkip: ["h-edge", "h-staging"] });
    return {
      focus: null,
      after: (ready) =>
        tool("tool:settings", () =>
          when(".set-skips", (list) => {
            list.closest(".set-row")?.scrollIntoView({ block: "start" });
            settled(ready);
          }),
        ),
    };
  }
  const prod = scene === "paste-prod";
  // edge-switch has no env tag (db-1 is tagged prod in this data).
  const id = prod ? st().open({ hostId: "h-prod-db" }, "prod-db") : st().open({ hostId: "h-edge" }, "edge-switch");
  up(id, prod ? ["bastion-eu", "db-jump", "prod-db"] : ["edge-switch"]);
  st().markUp(id, "backend-term");
  useUi.setState({ railOpen: false });
  return {
    focus: id,
    after: (ready) =>
      when<HTMLElement>(".tv-term .xterm", (t) => {
        if (scene === "menu-term") {
          const r = t.getBoundingClientRect();
          rightClick(t, r.left + 120, r.top + 80);
          return when(".menu[data-open]", () => settled(ready));
        }
        requestPaste(id, PASTED);
        when(".paste-preview", () => settled(ready));
      }),
  };
}

/** The M2 scene for `scene`, or null for an older board's scene. */
// ── Notification panel (boards M3NotificationPanel, M3NotificationEmpty) ─────────────────────────────────────────
const MIN = 60_000;
function notifyScene(scene: string): Scene {
  const full = scene === "notify-panel";
  useNotices.setState({ items: [] });
  useUi.setState({ railOpen: false });
  const at = Date.now();
  const os = (id: string, pretty: string, osId: string) =>
    rememberOs(id, { id: osId, id_like: [], pretty, kernel: "Linux", arch: "x86_64" }, at);
  if (full) {
    os("h-prod-db", "Ubuntu 24.04 LTS", "ubuntu");
    os("h-staging", "Rocky Linux 9.4", "rocky");
    os("h-replica", "Debian 12", "debian");
    os("h-edge", "Alpine 3.20", "alpine");
  }
  const prod = st().open({ hostId: "h-prod-db" }, "prod-db");
  up(prod, ["bastion-eu", "db-jump", "prod-db"]);
  st().markUp(prod, "backend-notify");
  if (full) {
    const stg = st().open({ hostId: "h-staging" }, "staging-web");
    up(stg, ["jump-stg", "staging-web"]);
    st().markUp(stg, "backend-stg");
    const post = (
      age: number,
      n: Omit<NoticeInput, "actions" | "link"> & Partial<Pick<NoticeInput, "actions" | "link">>,
    ) => {
      const id = notify.post({ actions: [], link: {}, ...n });
      useNotices.setState((x) => ({ items: x.items.map((i) => (i.id === id ? { ...i, at: at - age * MIN } : i)) }));
    };
    const none = () => {};
    const conflict = (name: string, source: string, hostId: string, age: number, place: string) =>
      post(age, {
        kind: "action",
        title: `${name} already exists`,
        source,
        hostId,
        link: {},
        place,
        actions: [
          { label: "Replace", run: none },
          { label: "Keep both", primary: true, run: none },
          { label: "Skip", run: none },
        ],
      });
    conflict("app.4f1c.js", "prod-db", "h-prod-db", 0, "prod-db › Files › /srv/app/releases/2026-11-18");
    conflict("default.conf", "staging-web", "h-staging", 3, "staging-web › Files › /etc/nginx/conf.d");
    post(6, {
      kind: "action",
      title: "Host key of db-jump changed · blocked",
      source: "db-replica",
      hostId: "h-replica",
      link: {},
      place: "Hosts › db-jump › Host key",
      actions: [{ label: "Review key", run: none }],
    });
    post(8, {
      kind: "action",
      title: "Allow Docker on web-01?",
      source: "web-01",
      meta: ["Docker"],
      link: {},
      place: "Settings › Extensions › Docker › Where it runs",
      actions: [
        { label: "Allow", run: none },
        { label: "Not here", run: none },
      ],
    });
    const dot = { kind: "notice" } as const;
    post(1, {
      ...dot,
      title: "Download failed: db-dump.sql.gz",
      source: "prod-db",
      hostId: "h-prod-db",
      place: "prod-db › Files › /srv/app/releases › Transfers",
      actions: [{ label: "Retry db-dump.sql.gz", icon: "retry", run: none }],
    });
    post(2, {
      ...dot,
      title: "Gave up after 6 tries",
      source: "edge-proxy",
      hostId: "h-edge",
      place: "edge-proxy › closed card",
      actions: [{ label: "Reconnect edge-proxy", icon: "play", run: none }],
    });
    post(4, {
      ...dot,
      title: "df -h /srv finished · 1 of 4 hosts failed",
      source: "Run",
      glyph: "run",
      meta: ["4 hosts"],
      place: "Run tab › df -h /srv › db-replica row",
      actions: [{ label: "Re-run failed", run: none }],
    });
    const old = (age: number, title: string, source: string, extra: Partial<NoticeInput> = {}) => {
      post(age, { ...dot, title, source, ...extra });
      useNotices.setState((x) => ({ items: x.items.map((i) => (i.title === title ? { ...i, read: true } : i)) }));
    };
    old(10, "Edit synced: app.conf", "prod-db", { hostId: "h-prod-db" });
    old(24, "Changed on the server since you opened it", "staging-web", { hostId: "h-staging", meta: ["nginx.conf"] });
    old(38, "Tunnel 15432 → db-replica:5432 stopped: port in use", "bastion-eu", { hostId: "h-edge" });
    old(52, "Rotate deploy-2024 finished · 1 host not switched", "Keychain", { glyph: "key", meta: ["edge-proxy"] });
    old(60, "Vault locked", "Hopkeel", { glyph: "lock" });
    old(120, "Restored 3 tabs · they connect when you open them", "Hopkeel");
  }
  return {
    focus: prod,
    after: (ready) => when<HTMLElement>(".bell", (b) => (b.click(), when(".np", () => settled(ready)))),
  };
}

export function m2Scene(scene: string): Scene | null {
  if (scene === "notify-panel" || scene === "notify-empty") return notifyScene(scene);
  if (scene.startsWith("tabs-overflow")) return tabsOverflow(scene);
  if (scene === "fields") return fields();
  if (scene === "toasts") return toasts();
  if (scene === "save-toasts") return saveToasts();
  if (scene === "settings-keys") return settingsKeys();
  if (scene === "palette" || scene === "palette-mid") return palette(scene);
  if (scene.startsWith("flyover-")) return flyover(scene);
  if (scene === "view-new") return newView();
  if (scene === "import-dialog") return importDialog();
  if (/^connect-(lost|retry|gaveup)(-split|-stacked)?$/.test(scene)) return connect(scene);
  if (scene.startsWith("xfer")) return transfers(scene);
  if (scene === "status-keys") return keySteps();
  if (scene === "status-run") return runTab();
  if (scene.startsWith("keys-")) return keys(scene);
  if (scene.startsWith("clip-")) return clip(scene);
  if (scene === "hosts-long") return longName();
  if (scene.startsWith("hosts-subfolders")) return subfolders(scene);
  if (scene === "menu-rename-folder") return renameFromMenu();
  if (scene === "menu-term") return terminal(scene);
  if (scene.startsWith("menu-")) return menus(scene);
  if (scene.startsWith("ed-")) return editors(scene);
  if (scene.startsWith("local-tab-")) return localTab(scene);
  if (scene.startsWith("images-")) return images(scene);
  if (scene.startsWith("disk-")) return disk();
  if (["paste-ask", "paste-prod", "menu-term", "settings-terminal"].includes(scene)) return terminal(scene);
  return null;
}
