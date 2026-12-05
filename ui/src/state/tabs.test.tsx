import { act, render } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const connect = vi.fn((..._a: unknown[]) => new Promise<string>(() => {}));
const openLocalSession = vi.fn((..._a: unknown[]) => new Promise<string>(() => {}));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage = () => {};
  },
}));
vi.mock("../bindings", () => ({
  commands: {
    connect: (...a: unknown[]) => connect(...a),
    openLocalSession: (...a: unknown[]) => openLocalSession(...a),
    lock: async () => {},
    sessionClose: async () => {},
    cancelConnect: async () => null,
    sessionAck: async () => {},
    sessionWrite: async () => {},
    sessionResize: async () => {},
  },
}));
import type { HostSummary } from "../bindings";
import { listCommands } from "../features/palette/commands";
import { useSession } from "../features/terminal/useSession";
import { useHosts } from "./hosts";
import { LOCAL_DEFAULTS } from "../features/local/localSettings";
import { LOCAL_TITLE, useSessions } from "./sessions";
import {
  flushTabs,
  readSettings,
  readTabs,
  restoreTabs,
  activateTab,
  DWELL_MS,
  selectTab,
  setSetting,
  suspendTabs,
  SETTINGS_KEY,
  TABS_KEY,
  useSettings,
} from "./tabs";
import { setActive, useUi } from "./ui";

const host = (id: string, label: string): HostSummary => ({
  id,
  label,
  hostname: `${label}.example`,
  folder: [],
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
});
const HOSTS = [host("h1", "prod-db"), host("h2", "bastion-eu"), host("h3", "staging-web")];
const save = (v: unknown) => localStorage.setItem(TABS_KEY, JSON.stringify(v));
const SAVED = {
  tabs: [
    { kind: "host", hostId: "h1", pinned: true },
    { kind: "host", hostId: "h2", pinned: false },
    { kind: "quick", target: "deploy@10.0.0.9:2222", pinned: false },
    { kind: "host", hostId: "h3", pinned: false },
  ],
  active: 3,
};
const titles = () => Object.values(useSessions.getState().sessions).map((s) => s.title);
const stateOf = (title: string) => Object.values(useSessions.getState().sessions).find((s) => s.title === title)?.state;
const idOf = (title: string) =>
  Object.entries(useSessions.getState().sessions).find(([, s]) => s.title === title)?.[0] ?? "";
const lockCmd = () => listCommands().find((c) => c.id === "vault.lock");

/** Mounts useSession for every session with a stand-in terminal, as TerminalView does. */
const fakeTerm = () => ({
  cols: 80,
  rows: 24,
  reset() {},
  write() {},
  onData: () => ({ dispose() {} }),
  onBinary: () => ({ dispose() {} }),
  onResize: () => ({ dispose() {} }),
});
function Probe({ id }: { id: string }) {
  const [term] = useState(fakeTerm);
  // why: the hook only calls the members fakeTerm provides; a real xterm cannot run in jsdom.
  useSession(id, term as unknown as Parameters<typeof useSession>[1]);
  return null;
}
function Views() {
  const ids = useSessions((s) => Object.keys(s.sessions).join());
  return (
    <>
      {ids
        .split(",")
        .filter(Boolean)
        .map((id) => (
          <Probe key={id} id={id} />
        ))}
    </>
  );
}
const unlock = () => act(() => useHosts.setState({ hosts: HOSTS, loaded: true }));

beforeEach(() => {
  suspendTabs();
  localStorage.clear();
  useSessions.setState({ sessions: {} });
  useHosts.setState({ hosts: [], loaded: false });
  useSettings.setState({
    restoreTabs: true,
    connectRestored: "lazy",
    termTheme: "follow",
    local: LOCAL_DEFAULTS,
    programTitles: true,
  });
  setActive("hosts");
  connect.mockClear();
  openLocalSession.mockClear();
});
afterEach(() => vi.useRealTimers());

it("round-trips: what is saved restores with order, pins and the active tab", () => {
  save(SAVED);
  useHosts.setState({ hosts: HOSTS, loaded: true });
  restoreTabs();
  expect(titles()).toEqual(["prod-db", "bastion-eu", "deploy@10.0.0.9:2222", "staging-web"]);
  expect(Object.values(useSessions.getState().sessions).map((s) => s.pinned)).toEqual([true, false, false, false]);
  expect(useUi.getState().active).toBe(idOf("staging-web"));
  flushTabs();
  expect(JSON.parse(localStorage.getItem(TABS_KEY) ?? "")).toEqual(SAVED);
});

it("saved tabs never contain program titles or foreground names", () => {
  save(SAVED);
  useHosts.setState({ hosts: HOSTS, loaded: true });
  restoreTabs();
  const st = useSessions.getState();
  for (const id of Object.keys(st.sessions)) {
    st.reconnect(id);
    st.markUp(id, "b");
    st.setOscTitle(id, "vim /home/me/secret-plan.txt");
    st.applyEvent(id, { type: "Foreground", data: { name: "vim-secret" } });
  }
  expect(Object.values(useSessions.getState().sessions).every((s) => s.oscTitle)).toBe(true);
  flushTabs();
  const raw = localStorage.getItem(TABS_KEY) ?? "";
  expect(raw).not.toMatch(/secret/);
  expect(JSON.parse(raw)).toEqual(SAVED);
});

it("ignores unknown, corrupt and old-shape data, entry by entry", () => {
  for (const raw of [
    "{not json",
    "null",
    "[]",
    '"x"',
    JSON.stringify({ tabs: "nope" }),
    JSON.stringify({ hosts: ["h1"] }),
  ]) {
    localStorage.setItem(TABS_KEY, raw);
    expect(readTabs()).toEqual({ tabs: [], active: null });
  }
  save({
    tabs: [
      { kind: "host", hostId: "h1" }, // old shape: no pinned flag
      { kind: "ssh", hostId: "h1", pinned: false },
      { kind: "quick", target: "has space@x", pinned: false },
      { kind: "quick", target: "user:secret@x", pinned: false },
      { kind: "host", hostId: "h2", pinned: false },
    ],
    active: 4,
  });
  expect(readTabs()).toEqual({ tabs: [{ kind: "host", hostId: "h2", pinned: false }], active: 0 });
  localStorage.setItem(SETTINGS_KEY, "{bad");
  // A broken settings blob reads as the defaults.
  const defaults = {
    restoreTabs: true,
    connectRestored: "lazy",
    termTheme: "follow",
    local: LOCAL_DEFAULTS,
    programTitles: true,
    detectOs: true,
    autoReconnect: false,
    pasteAsk: true,
    pasteSkip: [],
    copyOnSelect: false,
    rightClickPaste: false,
    ligatures: false,
    tabMode: "top",
    barWidth: 300,
    barCollapsed: false,
    expandOnHover: true,
    groupByVault: false,
    vaultColours: {},
    lastVault: null,
    finishedNotices: true,
  };
  expect(readSettings()).toEqual(defaults);
  localStorage.setItem(
    SETTINGS_KEY,
    JSON.stringify({ restoreTabs: "yes", connectRestored: "sometimes", termTheme: "default" }),
  );
  expect(readSettings()).toEqual(defaults);
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ programTitles: "off" }));
  expect(readSettings().programTitles).toBe(true);
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ programTitles: false }));
  expect(readSettings().programTitles).toBe(false);
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ detectOs: "no" }));
  expect(readSettings().detectOs).toBe(true);
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ detectOs: false }));
  expect(readSettings().detectOs).toBe(false);
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ termTheme: "hc-light" }));
  expect(readSettings().termTheme).toBe("hc-light");
  // Task T: the terminal input settings; the per-host paste opt-outs keep only ids.
  localStorage.setItem(
    SETTINGS_KEY,
    JSON.stringify({ pasteAsk: false, pasteSkip: ["h1", 2, null, "h1"], copyOnSelect: true, rightClickPaste: "on" }),
  );
  expect(readSettings()).toMatchObject({
    pasteAsk: false,
    pasteSkip: ["h1"],
    copyOnSelect: true,
    rightClickPaste: false,
  });
});

it("local tabs save as kind local, restore lazily as This device, and nothing starts before selection", () => {
  save({
    tabs: [
      { kind: "local", pinned: true },
      { kind: "local" }, // no pinned flag: dropped
      { kind: "local", pinned: "yes" },
      { kind: "host", hostId: "h1", pinned: false },
    ],
    active: 3,
  });
  expect(readTabs().tabs).toEqual([
    { kind: "local", pinned: true },
    { kind: "host", hostId: "h1", pinned: false },
  ]);
  useHosts.setState({ hosts: HOSTS, loaded: true });
  restoreTabs();
  const ids = Object.keys(useSessions.getState().sessions);
  const local = useSessions.getState().sessions[ids[0] ?? ""];
  expect(local?.title).toBe(LOCAL_TITLE);
  expect(local?.target).toEqual({ hostId: null, quick: null, local: true });
  // Lazy: the active (host) tab connects; the local tab stays idle until it is opened.
  expect(local?.state).toBe("idle");
  activateTab(ids[0] ?? "");
  expect(useSessions.getState().sessions[ids[0] ?? ""]?.state).toBe("connecting");
  flushTabs();
  expect(JSON.parse(localStorage.getItem(TABS_KEY) ?? "").tabs[0]).toEqual({ kind: "local", pinned: true });
});

it("local terminal settings are validated on read, field by field", () => {
  const read = (local: unknown) => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ local }));
    return readSettings().local;
  };
  expect(read({ shell: "/bin/zsh", args: ["-l", "-i"], cwd: "/srv" })).toEqual({
    shell: "/bin/zsh",
    args: ["-l", "-i"],
    cwd: "/srv",
  });
  expect(read({ shell: "C:\\Program Files\\PowerShell\\7\\pwsh.exe", args: [], cwd: "D:\\work" }).shell).toContain(
    "pwsh.exe",
  );
  expect(read({ shell: "zsh", args: Array(17).fill("a"), cwd: "relative" })).toEqual(LOCAL_DEFAULTS);
  expect(read({ shell: 7, args: [1], cwd: null })).toEqual(LOCAL_DEFAULTS);
  expect(read({ shell: "/bin/zsh", args: ["x".repeat(257)] })).toEqual({ shell: "/bin/zsh", args: [], cwd: "" });
  expect(read("nope")).toEqual(LOCAL_DEFAULTS);
});

it("drops tabs whose host was deleted, silently, and restores quick targets", () => {
  save(SAVED);
  useHosts.setState({ hosts: [HOSTS[0], HOSTS[2]].filter((h) => h !== undefined), loaded: true });
  restoreTabs();
  expect(titles()).toEqual(["prod-db", "deploy@10.0.0.9:2222", "staging-web"]);
  expect(Object.values(useSessions.getState().sessions)[1]?.target).toEqual({
    hostId: null,
    quick: "deploy@10.0.0.9:2222",
  });
});

it("stores only host ids and targets: no secrets, no titles, no session data", () => {
  useHosts.setState({ hosts: HOSTS, loaded: true });
  restoreTabs();
  const s = useSessions.getState();
  s.open({ hostId: "h1" }, "prod-db");
  s.open({ quick: "deploy@10.0.0.9" });
  s.open({ quick: "root:hunter2@10.0.0.9" }); // a password typed into the target is never written
  flushTabs();
  const raw = localStorage.getItem(TABS_KEY) ?? "";
  expect(raw).not.toContain("hunter2");
  const saved: unknown = JSON.parse(raw);
  if (typeof saved !== "object" || saved === null || !("tabs" in saved) || !Array.isArray(saved.tabs))
    throw new Error(`unexpected shape: ${raw}`);
  expect(Object.keys(saved).sort()).toEqual(["active", "tabs"]);
  const tabs: unknown[] = saved.tabs;
  expect(tabs).toHaveLength(2);
  for (const t of tabs) {
    expect(t).toEqual(expect.objectContaining({ kind: expect.any(String), pinned: false }));
    expect(Object.keys(Object(t)).every((k) => ["kind", "pinned", "hostId", "target"].includes(k))).toBe(true);
  }
});

it("with restore off only pinned tabs restore, and the next save drops the others", () => {
  save(SAVED);
  setSetting({ restoreTabs: false });
  useHosts.setState({ hosts: HOSTS, loaded: true });
  restoreTabs();
  expect(titles()).toEqual(["prod-db"]);
  expect(useUi.getState().active).toBe("hosts");
  flushTabs();
  expect(readTabs().tabs).toEqual([{ kind: "host", hostId: "h1", pinned: true }]);
});

it("saves changes debounced (~300 ms)", () => {
  vi.useFakeTimers();
  useHosts.setState({ hosts: HOSTS, loaded: true });
  restoreTabs();
  vi.runAllTimers();
  useSessions.getState().open({ hostId: "h2" }, "bastion-eu");
  vi.advanceTimersByTime(200);
  expect(readTabs().tabs).toEqual([]);
  vi.advanceTimersByTime(150);
  expect(readTabs()).toEqual({ tabs: [{ kind: "host", hostId: "h2", pinned: false }], active: 0 });
});

it("nothing connects while locked; lazy: only the active tab connects after unlock, selecting another starts it", async () => {
  save(SAVED);
  render(<Views />);
  // Locked: nothing restored, nothing connects.
  expect(connect).not.toHaveBeenCalled();
  unlock();
  act(() => restoreTabs());
  await vi.waitFor(() => expect(connect).toHaveBeenCalledTimes(1));
  expect(connect.mock.calls[0]?.[0]).toBe("h3");
  expect(stateOf("bastion-eu")).toBe("idle");
  act(() => activateTab(idOf("bastion-eu")));
  await vi.waitFor(() => expect(connect).toHaveBeenCalledTimes(2));
  expect(connect.mock.calls[1]?.[0]).toBe("h2");

  // Lock: sessions go, the saved list stays (bastion-eu now active), nothing reconnects.
  await act(async () => {
    await lockCmd()?.run();
  });
  expect(useSessions.getState().sessions).toEqual({});
  expect(useHosts.getState().loaded).toBe(false);
  expect(readTabs().tabs).toHaveLength(4);
  expect(readTabs().active).toBe(1);
  // The lock itself started nothing: still the two connects from before it.
  expect(connect).toHaveBeenCalledTimes(2);
  connect.mockClear();
  // Unlock again: the same tabs restore under the same rules.
  unlock();
  act(() => restoreTabs());
  expect(titles()).toEqual(["prod-db", "bastion-eu", "deploy@10.0.0.9:2222", "staging-web"]);
  await vi.waitFor(() => expect(connect).toHaveBeenCalledTimes(1));
  expect(connect.mock.calls[0]?.[0]).toBe("h2");
});

it("a restored local tab starts its shell only when selected, with this device's settings", async () => {
  save({
    tabs: [
      { kind: "local", pinned: false },
      { kind: "host", hostId: "h2", pinned: false },
    ],
    active: 1,
  });
  setSetting({ local: { shell: "/bin/zsh", args: ["-i"], cwd: "/srv" } });
  render(<Views />);
  unlock();
  act(() => restoreTabs());
  await vi.waitFor(() => expect(connect).toHaveBeenCalledTimes(1));
  expect(openLocalSession).not.toHaveBeenCalled();
  act(() => activateTab(idOf(LOCAL_TITLE)));
  await vi.waitFor(() => expect(openLocalSession).toHaveBeenCalledTimes(1));
  expect(openLocalSession.mock.calls[0]?.slice(2, 5)).toEqual(["/bin/zsh", ["-i"], "/srv"]);
  expect(connect).toHaveBeenCalledTimes(1);
  // Defaults go as null and no arguments: the backend picks the shell and folder.
  setSetting({ local: LOCAL_DEFAULTS });
  act(() => void useSessions.getState().open({ local: true }));
  await vi.waitFor(() => expect(openLocalSession).toHaveBeenCalledTimes(2));
  expect(openLocalSession.mock.calls[1]?.slice(2, 5)).toEqual([null, [], null]);
});

it("eager: every restored tab connects after unlock", async () => {
  save(SAVED);
  setSetting({ connectRestored: "eager" });
  render(<Views />);
  unlock();
  act(() => restoreTabs());
  await vi.waitFor(() => expect(connect).toHaveBeenCalledTimes(4));
  expect(connect.mock.calls.map((c) => c[0] ?? c[1])).toEqual(["h1", "h2", "deploy@10.0.0.9:2222", "h3"]);
});

it("restore runs once per unlock", () => {
  save(SAVED);
  useHosts.setState({ hosts: HOSTS, loaded: true });
  restoreTabs();
  restoreTabs();
  expect(titles()).toHaveLength(4);
});

it("a prompt cancelled on a restored tab's connect returns it to idle; other failures close it", () => {
  useSessions.getState().restore([
    { target: { hostId: "h1", quick: null }, title: "a", pinned: false },
    { target: { hostId: "h2", quick: null }, title: "b", pinned: false },
  ]);
  const s = useSessions.getState();
  s.reconnect(idOf("a"));
  s.reconnect(idOf("b"));
  s.fail(idOf("a"), { kind: "Cancelled", message: "password prompt cancelled for a" });
  s.fail(idOf("b"), { kind: "Ssh", message: "connection refused" });
  expect(stateOf("a")).toBe("idle");
  expect(stateOf("b")).toBe("closed");
});

it("only the Cancelled kind (or a rejected host key) counts as a cancel; an AuthFailed worded like one closes", () => {
  useSessions.getState().restore([
    { target: { hostId: "h1", quick: null }, title: "a", pinned: false },
    { target: { hostId: "h2", quick: null }, title: "b", pinned: false },
  ]);
  const s = useSessions.getState();
  s.reconnect(idOf("a"));
  s.reconnect(idOf("b"));
  s.fail(idOf("a"), { kind: "HostKeyRejected", message: "host key rejected" });
  s.fail(idOf("b"), { kind: "AuthFailed", message: "authentication failed for b: password prompt cancelled" });
  expect(stateOf("a")).toBe("idle");
  expect(stateOf("b")).toBe("closed");
});

it("keyboard selection connects an idle tab only after resting on it for DWELL_MS; activation connects at once", () => {
  vi.useFakeTimers();
  useSessions
    .getState()
    .restore(["a", "b", "c"].map((t) => ({ target: { hostId: t, quick: null }, title: t, pinned: false })));
  // Passing over a and b: nothing connects.
  selectTab(idOf("a"));
  vi.advanceTimersByTime(DWELL_MS - 50);
  selectTab(idOf("b"));
  vi.advanceTimersByTime(DWELL_MS - 50);
  expect([stateOf("a"), stateOf("b")]).toEqual(["idle", "idle"]);
  vi.advanceTimersByTime(50);
  expect([stateOf("a"), stateOf("b")]).toEqual(["idle", "connecting"]);
  // Moving away before the dwell ends connects nothing.
  selectTab(idOf("c"));
  setActive("hosts");
  vi.advanceTimersByTime(DWELL_MS * 2);
  expect(stateOf("c")).toBe("idle");
  // Activation (click, Enter) connects at once, also on the tab that is already active.
  setActive(idOf("c"));
  activateTab(idOf("c"));
  expect(stateOf("c")).toBe("connecting");
  // Locking drops a pending dwell.
  useSessions.getState().restore([{ target: { hostId: "d", quick: null }, title: "d", pinned: false }]);
  selectTab(idOf("d"));
  suspendTabs();
  vi.advanceTimersByTime(DWELL_MS);
  expect(stateOf("d")).toBe("idle");
});

it("restores nothing into sessions already open, as after a hot reload resets the once-guard, and saves no duplicates", () => {
  save(SAVED);
  useHosts.setState({ hosts: HOSTS, loaded: true });
  useSessions.getState().restore([{ target: { hostId: "h1", quick: null }, title: "prod-db", pinned: true }]);
  restoreTabs();
  expect(titles()).toEqual(["prod-db"]);
  flushTabs();
  expect(readTabs().tabs).toEqual([{ kind: "host", hostId: "h1", pinned: true }]);
});

const RD = {
  serverId: "gs-1",
  serverName: "Work desktops",
  dataSource: "postgresql",
  connectionId: "7",
  protocol: "rdp",
};

it("a remote desktop tab is saved by ids and names only, and restores idle with its target", () => {
  useHosts.setState({ hosts: HOSTS, loaded: true });
  restoreTabs();
  useSessions.getState().open({ remote: RD }, "Office desktop");
  flushTabs();
  const raw = localStorage.getItem(TABS_KEY) ?? "";
  const [t] = JSON.parse(raw).tabs;
  expect(t).toEqual({ kind: "remote", ...RD, title: "Office desktop", pinned: false });
  // Nothing that could be a token or a session: only these fields.
  expect(Object.keys(t).sort()).toEqual(
    ["kind", "pinned", "serverId", "serverName", "dataSource", "connectionId", "protocol", "title"].sort(),
  );
  // Next launch: it comes back idle, and connects (or asks to sign in) when opened.
  suspendTabs();
  useSessions.setState({ sessions: {} });
  restoreTabs();
  const [s] = Object.values(useSessions.getState().sessions);
  expect(s?.title).toBe("Office desktop");
  expect(s?.target).toEqual({ hostId: null, quick: null, remote: RD });
  expect(s?.state).toBe("connecting"); // the saved active tab, lazy mode: it is opened
});

it("a malformed remote entry is dropped", () => {
  save({
    tabs: [
      { kind: "remote", ...RD, title: "ok", pinned: false },
      { kind: "remote", serverId: "", connectionId: "7", title: "x", pinned: false },
      { kind: "remote", ...RD, protocol: 3, title: "x", pinned: false },
    ],
    active: null,
  });
  expect(readTabs().tabs).toEqual([{ kind: "remote", ...RD, title: "ok", pinned: false }]);
});
