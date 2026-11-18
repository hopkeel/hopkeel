// Dev-only visual harness (`/visual.html?s=terminal|direct|hosts|states|identity`): the real app on a mocked backend, driven into the
// states the mockup boards show. Not part of `vite build`.
// oxlint-disable-next-line import/no-unassigned-import -- installs the IPC mock before the app module runs
import "./ipc";
// oxlint-disable-next-line import/no-unassigned-import -- the real entry point: fonts, tokens, theme and <App/>
import "../main";
import { registerRailCard } from "../features/rail/cards";
import { useSessions } from "../state/sessions";
import { openEditor } from "../state/ui";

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
} else if (scenario === "identity") {
  // New identity in the Keychain (auth = key, Key source = Generate new); no sessions.
} else {
  const prod = s.open({ hostId: "h-prod-db" }, "prod-db");
  const stg = s.open({ hostId: "h-staging" }, "staging-web");
  up(prod, ["bastion-eu", "db-jump", "prod-db"]);
  up(stg, ["jump-stg", "staging-web"]);
  focus = scenario === "terminal" ? prod : null;
}

// Selects the scenario's tab once the shell has rendered, then flags readiness for the capture script.
const ready = () => void (document.documentElement.dataset.visualReady = "1");
// The Shell registers its editor opener in an effect, which can run after the tab first paints: retry until it opens.
const openIdentity = () => {
  if (document.getElementById("tab-tool:keychain")) return ready();
  openEditor("identity");
  requestAnimationFrame(openIdentity);
};
const settle = () => {
  const tab = focus ? document.getElementById(`tab-${focus}`) : document.getElementById("tab-hosts");
  if (!tab) return void requestAnimationFrame(settle);
  tab.click();
  tab.blur();
  if (scenario === "identity") openIdentity();
  else ready();
};
requestAnimationFrame(settle);
