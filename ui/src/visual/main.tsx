// Dev-only visual harness (`/visual.html?s=terminal|colour|direct|hosts|states|identity|restore|settings|os|os-hosts`): the real app on a mocked backend, driven into the
// states the mockup boards show. Not part of `vite build`.
// oxlint-disable-next-line import/no-unassigned-import -- installs the IPC mock before the app module runs
import "./ipc";
// oxlint-disable-next-line import/no-unassigned-import -- the real entry point: fonts, tokens, theme and <App/>
import "../main";
import { rememberOs } from "../features/os/osCache";
import { registerRailCard } from "../features/rail/cards";
import { useSessions } from "../state/sessions";
import { TABS_KEY } from "../state/tabs";
import { openEditor, setActive, useUi } from "../state/ui";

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
const s = useSessions.getState();
let focus: string | null = null;
if (scenario === "states") {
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
  s.applyEvent(old, { type: "Closed", data: "Session ended" });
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
} else if (scenario === "settings" || scenario === "identity") {
  // identity: New identity in the Keychain (auth = key, Key source = Generate new). settings: Settings › General.
} else {
  const prod = s.open({ hostId: "h-prod-db" }, "prod-db");
  const stg = s.open({ hostId: "h-staging" }, "staging-web");
  up(prod, ["bastion-eu", "db-jump", "prod-db"]);
  up(stg, ["jump-stg", "staging-web"]);
  focus = scenario === "terminal" || scenario === "colour" ? prod : null;
}

// Selects the scenario's tab once the shell has rendered, then flags readiness for the capture script.
const ready = () => void (document.documentElement.dataset.visualReady = "1");
// The Shell registers its editor opener in an effect, which can run after the tab first paints: retry until it opens.
const openIdentity = () => {
  if (document.getElementById("tab-tool:keychain")) return ready();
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
const settle = () => {
  const tab = focus ? document.getElementById(`tab-${focus}`) : document.getElementById("tab-hosts");
  if (!tab) return void requestAnimationFrame(settle);
  tab.click();
  tab.blur();
  if (scenario === "identity") openIdentity();
  else if (scenario === "restore") restored();
  else if (scenario === "settings") openSettings();
  else ready();
};
requestAnimationFrame(settle);
