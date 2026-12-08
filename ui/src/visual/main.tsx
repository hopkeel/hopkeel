// Dev-only visual harness (`/visual.html?s=terminal|colour|direct|hosts|states|identity|restore|settings|os|os-hosts|os-legend|connect|connect-fail|connect-log|logo|local|local-hosts|local-settings|security|security-on|unlock-code|totp|totp-editor|totp-prompt|titles|titles-local|tunnels|tunnels-editor|sidepane|sidepane-max|files|files-transfers|files-attention|split`, and the
// M2 scenes in visual/m2.tsx plus docker-logs): the real app on a mocked backend, driven into the
// states the mockup boards show. Not part of `vite build`.
// oxlint-disable-next-line import/no-unassigned-import -- installs the IPC mock before the app module runs
import "./ipc";
// oxlint-disable-next-line import/no-unassigned-import -- the real entry point: fonts, tokens, theme and <App/>
import "../main";
import { emit } from "@tauri-apps/api/event";
import { createRoot } from "react-dom/client";
import { PROMPT_EVENT, type ChainProgressDto, type TransferEvent } from "../bindings";
import { applyTransfer, setFiles } from "../features/files/useSftp";
import { LogoMotion } from "../features/brand/LogoMotion";
import type { MarkKey } from "../features/os/marks";
import { MARKS } from "../features/os/marks";
import { rememberOs } from "../features/os/osCache";
import type { Glyph } from "../features/os/osShape";
import { OsGlyph, OsMark } from "../features/os/OsGlyph";
import { registerRailCard } from "../features/rail/cards";
import { splitPane, usePanes } from "../features/panes/panes";
import { addView, setMax, togglePane } from "../features/sidepane/useSidePane";
import { registerSideView } from "../features/sidepane/views";
import { useSessions } from "../state/sessions";
import { TABS_KEY, useSettings } from "../state/tabs";
import { LAYOUTS_KEY, useSplit } from "../features/split/split";
import { openEditor, setActive, useUi } from "../state/ui";
import { defineBoardExtensions } from "./extensions";
import { setWhere } from "../extensions/prefs";
import { m2Scene } from "./m2";
import { vaultScene } from "./vaults";
import { ownerScene } from "./owner";
import { deviceScene } from "./devices";
import { sessionScene } from "./sessions";
import { remoteScene } from "./remote";
import { editScene } from "./edit";
import { taskScene } from "./tasks";
import { PRE_UNLOCK } from "./devicesIpc";
import { updateScene } from "./updates";

// A stand-in extension card so the card menu shows its provider line and "Extension settings…" (M2 content).
registerRailCard({
  id: "stats.processes",
  title: "Processes",
  order: 60,
  provider: "Host Stats",
  defaultCollapsed: true,
  summary: () => "top 5",
  render: () => <p>postgres 12.4% cpu</p>,
});

const up = (id: string, labels: string[]) => {
  const s = useSessions.getState();
  labels.forEach((label, hop_index) =>
    s.applyEvent(id, { type: "Progress", data: { hop_index, label, state: { type: "Up" } } }),
  );
};

const scenario = new URLSearchParams(location.search).get("s") ?? "terminal";
// Scenes share one browser profile: a vault an earlier scene opened (remembered since owner R4) or a layout it saved
// never carries into this one.
useSettings.setState({ lastVault: null });
localStorage.removeItem(LAYOUTS_KEY);
useSplit.setState({ saved: [] });
const s = useSessions.getState();
let focus: string | null = null;
// Task V: the M2 screens (visual/m2.tsx) go first, so their names never fall into an older prefix branch.
const m2 =
  updateScene(scenario) ??
  taskScene(scenario) ??
  sessionScene(scenario) ??
  remoteScene(scenario) ??
  editScene(scenario) ??
  ownerScene(scenario) ??
  deviceScene(scenario) ??
  vaultScene(scenario) ??
  m2Scene(scenario);
if (m2) focus = m2.focus;
else if (scenario === "states") {
  // ChromeStates board: connecting, up (active), failed at hop 2, closed.
  s.open({ hostId: "h-staging" }, "staging-web");
  focus = s.open({ hostId: "h-prod-db" }, "prod-db");
  up(focus, ["bastion-eu", "db-jump", "prod-db"]);
  const bad = s.open({ hostId: "h-replica" }, "db-replica");
  up(bad, ["bastion-eu"]);
  s.applyEvent(bad, {
    type: "Progress",
    data: { hop_index: 1, label: "db-jump", state: { type: "Failed", data: "host key changed" } },
  });
  s.fail(bad, { kind: "Ssh", message: "host key changed" });
  const old = s.open({ hostId: "h-edge" }, "edge-switch");
  up(old, ["edge-switch"]);
  s.applyEvent(old, { type: "Closed", data: { reason: "Session ended", hop: null } });
} else if (scenario === "direct") {
  focus = s.open({ hostId: "h-edge" }, "edge-switch");
  up(focus, ["edge-switch"]);
  // Shows the session-warning notice (top-right of the terminal).
  s.applyEvent(focus, { type: "Warning", data: "the accepted host key was not saved: disk full" });
} else if (scenario === "restore") {
  // Restore board: the saved tabs come back through the real restore path (after "unlock" and the host list).
  // No saved active tab, so nothing connects on its own; the scenario then connects prod-db and shows staging-web idle.
  localStorage.setItem(
    TABS_KEY,
    JSON.stringify({
      tabs: [
        { kind: "host", hostId: "r-prod", pinned: true },
        { kind: "host", hostId: "r-bastion", pinned: true },
        { kind: "host", hostId: "r-stg", pinned: false },
        { kind: "host", hostId: "r-api", pinned: false },
      ],
      active: null,
    }),
  );
} else if (scenario === "os" || scenario === "os-hosts") {
  // OsGlyphs board: detected OSes in the cache ("today 10:02"); new-box never detected. Tabs: prod-db up (active),
  // staging-web connecting, edge-proxy failed, build-win restored idle. os-hosts shows the Hosts tab instead.
  const at = new Date().setHours(10, 2, 0, 0);
  const os = (id: string, pretty: string, kernel: string, id_like: string[] = []) => ({
    id,
    id_like,
    pretty,
    kernel,
    arch: "x86_64",
  });
  rememberOs("o-prod", os("ubuntu", "Ubuntu 24.04 LTS", "Linux 6.8", ["debian"]), at);
  rememberOs("o-stg", os("rocky", "Rocky Linux 9.4", "Linux 5.14.0", ["rhel", "centos", "fedora"]), at);
  rememberOs("o-edge", os("alpine", "Alpine 3.20", "Linux 6.6.32"), at);
  rememberOs("o-win", os("", "Windows Server 2022", "MINGW64_NT-10.0-20348 3.5.4"), at);
  const prod = s.open({ hostId: "o-prod" }, "prod-db");
  up(prod, ["prod-db"]);
  s.open({ hostId: "o-stg" }, "staging-web");
  const edge = s.open({ hostId: "o-edge" }, "edge-proxy");
  s.fail(edge, { kind: "Ssh", message: "connection refused" });
  s.restore([{ target: { hostId: "o-win", quick: null }, title: "build-win", pinned: false }]);
  focus = scenario === "os" ? prod : null;
} else if (scenario.startsWith("connect")) {
  // Connecting board (Task 28): prod-db mid-route (bastion-eu up, db-jump authenticating), or failed at db-jump;
  // connect-log adds the board's log lines with the panel open.
  const id = s.open({ hostId: "h-prod-db" }, "prod-db");
  focus = id;
  const hop = (hop_index: number, label: string, state: ChainProgressDto["state"]) =>
    s.applyEvent(id, { type: "Progress", data: { hop_index, label, state } });
  hop(0, "bastion-eu", { type: "Up" });
  // M3Rotation: the quiet sign-in retry that worked (connect-signin), and the one that didn't (connect-signin-failed).
  const signin = scenario.startsWith("connect-signin");
  const fail = scenario === "connect-fail" || scenario === "connect-signin-failed";
  hop(
    1,
    "db-jump",
    fail ? { type: "Failed", data: signin ? "sign-in refused" : "refused the connection" } : { type: "Authenticating" },
  );
  const lines: [number, string][] = [
    [19, "resolve bastion-eu.example.net → 203.0.113.7"],
    [38, "tcp 203.0.113.7:22 connected"],
    [75, "host key ssh-ed25519 SHA256:q3Vx…9fPa · known, matches"],
    [77, "kex curve25519-sha256 · cipher chacha20-poly1305@openssh.com"],
    [111, "auth publickey (ssh-ed25519) · accepted"],
    [118, "direct-tcpip → db-jump:22 via bastion-eu"],
    [143, "host key ssh-ed25519 SHA256:Lk2m…a7Rq · known, matches"],
    [147, "auth none · rejected (publickey, password)"],
  ];
  for (const [at_ms, text] of lines) s.applyEvent(id, { type: "Log", data: { at_ms, hop: 0, level: "Info", text } });
  if (signin) {
    s.applyEvent(id, { type: "SignIn", data: { type: "Refused", kind: "Password" } });
    s.applyEvent(id, { type: "SignIn", data: { type: "Retried", vault: "Platform team" } });
    s.applyEvent(id, {
      type: "SignIn",
      data: fail
        ? {
            type: "StillRefused",
            host: "db-jump",
            kind: "Password",
            by: "Priya",
            at: Math.floor(Date.now() / 1000) - 300,
          }
        : { type: "Connected" },
    });
  }
  if (signin && fail)
    s.fail(id, { kind: "AuthFailed", message: "authentication failed for db-jump: server offers: password" });
  else if (fail) {
    s.applyEvent(id, {
      type: "Log",
      data: { at_ms: 150, hop: 1, level: "Error", text: "db-jump: failed (Ssh): channel open failed: connect refused" },
    });
    s.fail(id, { kind: "Ssh", message: "refused the connection" });
  }
  if (scenario === "connect-log") s.setLogOpen(id, true);
} else if (scenario === "logo") {
  // LogoMotion board, A + C card: the launch motion on the board's 200px stage (top-left), for its final frame.
  const stage = document.createElement("div");
  stage.id = "logo-stage";
  stage.style.cssText =
    "position:fixed;left:0;top:0;z-index:9999;width:200px;height:200px;border-radius:10px;--lm-hole:#0b0d10;" +
    "background:radial-gradient(circle at 50% 50%, rgba(94,234,212,.08), transparent 70%), #0b0d10";
  document.body.append(stage);
  createRoot(stage).render(<LogoMotion mode="launch" size={200} />);
} else if (scenario === "os-legend") {
  // Task 34: every official mark and Hopkeel fallback at 16 and 24px, with the failed badge over the 16px ones.
  const sheet = document.createElement("div");
  sheet.id = "os-legend";
  sheet.style.cssText =
    "position:fixed;inset:0;z-index:9999;background:var(--ground);color:var(--text);padding:16px;font:12px Inter,sans-serif;" +
    "display:grid;grid-template-columns:repeat(auto-fill,150px);gap:10px;align-content:start";
  document.body.append(sheet);
  const marks = Object.keys(MARKS).map((k): [string, Glyph] => [k, { shape: "mark", mark: k as MarkKey }]);
  const own = (shape: "window" | "router" | "unknown"): [string, Glyph] => [shape, { shape, mark: null }];
  createRoot(sheet).render(
    [...marks, own("window"), own("router"), own("unknown")].map(([name, glyph]) => (
      <div key={name} style={{ display: "flex", alignItems: "center", gap: 10 }}>
        <span className="osg">
          <OsGlyph glyph={glyph} />
        </span>
        <span className="osg" style={{ width: 24, height: 24 }}>
          <OsGlyph glyph={glyph} size={24} />
        </span>
        <OsMark glyph={glyph} label={name} state="failed" />
        {name}
      </div>
    )),
  );
} else if (scenario.startsWith("local")) {
  // Task 29: a running local tab (shown by "local"; behind the Hosts list for "local-hosts", so the row has its badge),
  // or Settings › General scrolled to Local terminal.
  if (scenario !== "local-settings") {
    const local = s.open({ local: true });
    focus = scenario === "local" ? local : null;
  }
} else if (scenario.startsWith("titles")) {
  // Task 33: program titles. prod-db runs vim (an SSH title), staging-web a long command that truncates, and the local
  // tab shows its foreground fallback (sleep). "titles" selects prod-db, "titles-local" the local tab (its rail).
  const prod = s.open({ hostId: "h-prod-db" }, "prod-db");
  // Its title comes from the mocked shell's output (visual/ipc.ts): OSC 1 then OSC 2, parsed by xterm.
  up(prod, ["bastion-eu", "db-jump", "prod-db"]);
  const stg = s.open({ hostId: "h-staging" }, "staging-web");
  up(stg, ["jump-stg", "staging-web"]);
  s.setOscTitle(stg, "tail -f /var/log/nginx/access.log /var/log/nginx/error.log --retry");
  const local = s.open({ local: true });
  s.applyEvent(local, { type: "Foreground", data: { name: "sleep" } });
  focus = scenario === "titles" ? prod : local;
} else if (scenario.startsWith("totp")) {
  // TotpSsh board (Task 31): prod-db up with its One-time code rail card; totp-editor opens its editor, totp-prompt
  // shows the keyboard-interactive prompt with the code filled from the vault.
  focus = s.open({ hostId: "h-prod-db" }, "prod-db");
  up(focus, ["bastion-eu", "db-jump", "prod-db"]);
} else if (scenario.startsWith("extensions")) {
  // Extensions board (Settings › Extensions, Docker selected) and, with extensions-cards, the Cards board's
  // checklist with the extension groups over prod-db's rail.
  localStorage.removeItem("hopkeel.extensions");
  defineBoardExtensions();
  if (scenario === "extensions-cards") {
    focus = s.open({ hostId: "h-prod-db" }, "prod-db");
    up(focus, ["bastion-eu", "db-jump", "prod-db"]);
  }
} else if (scenario === "unlock-code") {
  // Task 32: the one-time code step (app_status is NeedsCode); the capture script types into it.
} else if (scenario === "settings" || scenario === "identity" || scenario.startsWith("security")) {
  // identity: New identity in the Keychain (auth = key, Key source = Generate new). settings: Settings › General.
  // security: Settings › Security (Task 30); the capture script opens the dialog.
} else if (scenario === "files-attention") {
  // P23: prod-db (active, pane closed) and staging-web (background) each wait on a conflict answer: the title bar's
  // amber pill, and the amber dot on staging-web's tab.
  useUi.setState({ railOpen: false });
  const stg = s.open({ hostId: "h-staging" }, "staging-web");
  up(stg, ["jump-stg", "staging-web"]);
  focus = s.open({ hostId: "h-prod-db" }, "prod-db");
  up(focus, ["bastion-eu", "db-jump", "prod-db"]);
  const conflict = { type: "Conflict", data: { name: "current", existing_size: 10, existing_mtime: null } } as const;
  for (const [tab, id] of [
    [focus, "c1"],
    [stg, "c2"],
  ] as const)
    applyTransfer(
      tab,
      "b1",
      { id, label: "current", dir: "Up", state: conflict },
      "/srv/app/releases",
      "deploy@prod-db",
    );
} else if (scenario.startsWith("files")) {
  // Task 10: the real Files view (mocked SFTP) in the Sidepane board's frame, above a stand-in Docker region.
  // files-transfers adds board 4's transfers block (two running, one queued).
  registerSideView({
    id: "core.docker",
    title: "Docker",
    order: 20,
    subtitle: () => "2 compose projects · 7 containers",
    render: () => <p style={{ padding: 12 }}>Docker body</p>,
  });
  useUi.setState({ railOpen: false });
  focus = s.open({ hostId: "h-prod-db" }, "prod-db");
  up(focus, ["bastion-eu", "db-jump", "prod-db"]);
  const ctx = { tabId: focus, hostId: "h-prod-db", backendId: null, route: null };
  togglePane(ctx);
  addView(ctx, "core.files");
  addView(ctx, "core.docker");
  // The board lists .env.production, so hidden files are shown.
  setFiles(focus, { hidden: true });
  if (scenario === "files-transfers") {
    const t = (id: string, label: string, state: TransferEvent["state"]) =>
      applyTransfer(focus ?? "", "b1", { id, label, dir: id === "x3" ? "Down" : "Up", state });
    t("x1", "app.4f1c.js", { type: "Running", data: { done: 503_000, total: 812_000 } });
    t("x2", "assets/ (38 files)", { type: "Running", data: { done: 1_240_000, total: 6_200_000 } });
    t("x3", "logs/access.log.gz", { type: "Queued" });
  }
} else if (scenario.startsWith("docker")) {
  // Task 16: the real Docker view (ext_exec mocked with the fixture's fake docker output) below the real Files view,
  // in the Sidepane board's frame; docker-max maximizes it (SidepaneMax board). app-worker-1 is selected, as on both.
  setWhere("docker", { mode: "all" });
  useUi.setState({ railOpen: false });
  focus = s.open({ hostId: "h-prod-db" }, "prod-db");
  up(focus, ["bastion-eu", "db-jump", "prod-db"]);
  const ctx = { tabId: focus, hostId: "h-prod-db", backendId: null, route: null };
  togglePane(ctx);
  addView(ctx, "core.files");
  addView(ctx, "docker.containers");
  if (scenario === "docker-max") setMax(focus, "docker.containers");
} else if (scenario.startsWith("sidepane")) {
  // Sidepane board frame: stand-in Files and Docker views (their bodies arrive with Tasks 10+); the rail is closed as on the board.
  registerSideView({
    id: "core.files",
    title: "Files",
    order: 1,
    subtitle: () => "/srv/app/releases",
    render: () => <p style={{ padding: 12 }}>Files body</p>,
  });
  registerSideView({
    id: "core.docker",
    title: "Docker",
    order: 2,
    subtitle: () => "2 compose projects · 7 containers",
    render: () => <p style={{ padding: 12 }}>Docker body</p>,
  });
  useUi.setState({ railOpen: false });
  focus = s.open({ hostId: "h-prod-db" }, "prod-db");
  up(focus, ["bastion-eu", "db-jump", "prod-db"]);
  const ctx = { tabId: focus, hostId: "h-prod-db", backendId: null, route: null };
  togglePane(ctx);
  addView(ctx, "core.files");
  addView(ctx, "core.docker");
  if (scenario === "sidepane-max") setMax(focus, "core.files");
} else if (scenario === "split") {
  // Split panes: prod-db | (staging-web / prod-db), broadcast on the two prod-db panes.
  useUi.setState({ railOpen: false });
  focus = s.open({ hostId: "h-prod-db" }, "prod-db");
  up(focus, ["bastion-eu", "db-jump", "prod-db"]);
  const stg = splitPane(focus, "row", { hostId: "h-staging" }, "staging-web");
  up(stg, ["jump-stg", "staging-web"]);
  const again = splitPane(focus, "column", { hostId: "h-prod-db" }, "prod-db");
  up(again, ["bastion-eu", "db-jump", "prod-db"]);
  usePanes.getState().setBroadcast(focus, [focus, again]);
} else {
  const prod = s.open({ hostId: "h-prod-db" }, "prod-db");
  const stg = s.open({ hostId: "h-staging" }, "staging-web");
  up(prod, ["bastion-eu", "db-jump", "prod-db"]);
  up(stg, ["jump-stg", "staging-web"]);
  focus = scenario === "terminal" || scenario === "colour" ? prod : null;
}

// Selects the scenario's tab once the shell has rendered, then flags readiness for the capture script.
const ready = () => {
  delete document.documentElement.dataset.visualWaiting;
  document.documentElement.dataset.visualReady = "1";
};
// The Shell registers its editor opener in an effect, which can run after the tab first paints: retry until it opens.
const openIdentity = () => {
  if (document.getElementById("tab-tool:keychain")?.getAttribute("aria-selected") === "true") return ready();
  openEditor("identity");
  requestAnimationFrame(openIdentity);
};
const restored = () => {
  const ids = Object.keys(useSessions.getState().sessions);
  const [prod, , stg] = ids;
  if (!prod || !stg) return void requestAnimationFrame(restored);
  useSessions.getState().reconnect(prod);
  setActive(stg); // not selectTab: that would start staging-web's connect
  ready();
};
const openSettings = () => {
  if (document.getElementById("tab-tool:settings")) return ready();
  useUi.getState().openTool("tool:settings");
  requestAnimationFrame(openSettings);
};
const openTunnels = () => {
  if (document.getElementById("tab-tool:tunnels")) return ready();
  useUi.getState().openTool("tool:tunnels");
  requestAnimationFrame(openTunnels);
};
const openHostTunnels = () => {
  if (document.querySelector("[role=dialog]")) return ready();
  openEditor("tunnels", "h-prod-db");
  requestAnimationFrame(openHostTunnels);
};
const openSecurity = () => {
  const nav = document.querySelector<HTMLButtonElement>(".set-nav-item:nth-child(2)");
  if (!nav) {
    useUi.getState().openTool("tool:settings");
    return void requestAnimationFrame(openSecurity);
  }
  nav.click();
  ready();
};
// Like openIdentity: the editor opener registers in an effect, so retry until the dialog is there.
const openHostEditor = () => {
  if (document.querySelector("[role=dialog]")) return ready();
  openEditor("host", "h-prod-db");
  requestAnimationFrame(openHostEditor);
};
// Docker scenes: select app-worker-1 once the polled list is there.
const pickWorker = () => {
  const row = [...document.querySelectorAll<HTMLButtonElement>(".dk-crow")].find((b) =>
    b.textContent?.includes("app-worker-1"),
  );
  if (!row) return void requestAnimationFrame(pickWorker);
  row.click();
  row.blur();
  if (scenario !== "docker-logs") return ready();
  // Task V: the Logs tab, whose Refresh sits beside the card's text Restart (P77).
  const logs = () => {
    const tab = [...document.querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent === "Logs");
    if (!tab) return void requestAnimationFrame(logs);
    tab.click();
    requestAnimationFrame(ready);
  };
  logs();
};
const settle = () => {
  // Task 15u: the start screen (pairing) and the locked screen (recovery) have no tabs.
  if (PRE_UNLOCK) {
    if (!document.querySelector(".gate")) return void requestAnimationFrame(settle);
    return m2?.after?.(ready);
  }
  if (scenario === "unlock-code") {
    if (!document.querySelector(".code-input")) return void requestAnimationFrame(settle);
    return ready();
  }
  const tab = focus ? document.getElementById(`tab-${focus}`) : document.getElementById("tab-hosts");
  if (!tab) return void requestAnimationFrame(settle);
  tab.click();
  tab.blur();
  if (m2?.after) m2.after(ready);
  else if (scenario === "identity") openIdentity();
  else if (scenario === "restore") restored();
  else if (scenario === "settings") openSettings();
  else if (scenario.startsWith("security")) openSecurity();
  else if (scenario === "totp-editor") openHostEditor();
  else if (scenario === "tunnels") openTunnels();
  else if (scenario === "tunnels-editor") openHostTunnels();
  else if (scenario === "totp-prompt") {
    const kind = {
      type: "KeyboardInteractive",
      hop: "prod-db",
      name: "",
      instructions: "",
      prompts: [{ text: "Verification code:", echo: false, vault_code: "482913", rejected_note: null }],
    } as const;
    void emit(PROMPT_EVENT, { prompt_id: "p-totp", kind }).then(ready);
  } else if (scenario === "extensions") {
    useUi.setState({ settingsFocus: "extensions" });
    openSettings();
  } else if (scenario === "extensions-cards") {
    if (focus) useUi.setState({ cardsOpen: focus });
    ready();
  } else if (scenario.startsWith("docker")) pickWorker();
  else if (scenario === "local-settings") {
    useUi.setState({ settingsFocus: "local" });
    openSettings();
  } else ready();
};
requestAnimationFrame(settle);
