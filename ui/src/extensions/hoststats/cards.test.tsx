import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { defineExtension, forgetExtensions, setExtensionOn } from "../registry";
import { readExtPrefs, setOption, useExtStore } from "../prefs";
import { useHosts } from "../../state/hosts";
import { useSessions, type Session } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { Rail } from "../../features/rail/Rail";
import { useRailPrefs, setHidden } from "../../features/rail/prefs";
import { host } from "../testManifest";
import idle from "./fixtures/busybox.txt?raw";
import busybox from "./fixtures/busybox-busy.txt?raw";
import { resetStats } from "./cards";
import { HOST_STATS } from "./index";

const exec = vi.hoisted(() => vi.fn());
const win = vi.hoisted(() => ({ on: false }));
vi.mock("../../app/platform", async (orig: () => Promise<Record<string, unknown>>) => ({
  ...(await orig()),
  get IS_WINDOWS() {
    return win.on;
  },
}));
vi.mock("../../bindings", async (orig: () => Promise<Record<string, unknown>>) => ({
  ...(await orig()),
  commands: { extExec: exec },
}));

const out = (stdout: string) => ({ stdout, exit: 0, truncated: false, warning: null });
/** A real store entry (the rail's built-in cards read many fields), brought up and bound to backend "b1". */
const session = (p: Partial<Session> = {}): Session => {
  const id = useSessions.getState().open({ hostId: "h1" }, undefined, "s1");
  useSessions.setState((s) => ({
    sessions: { ...s.sessions, [id]: { ...s.sessions[id]!, tab: "s1", state: "up", backendId: "b1", ...p } },
  }));
  return useSessions.getState().sessions[id]!;
};

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  win.on = false;
  resetStats();
  exec.mockReset().mockResolvedValue(out(busybox));
  localStorage.clear();
  useExtStore.setState(readExtPrefs(), true);
  useRailPrefs.setState({ collapsed: {}, order: [], hidden: {} });
  useSessions.setState({ sessions: {} });
  useHosts.setState({ hosts: [host()] });
  useUi.setState({ railOpen: true, cardsOpen: null, active: "s1" });
  defineExtension(HOST_STATS);
});
afterEach(() => {
  forgetExtensions();
  vi.useRealTimers();
});

const rail = (s = session()) => render(<Rail tabId="s1" hostId="h1" session={s} />);

it("disk card summarises the fullest mount and warns at the threshold", async () => {
  rail();
  expect(await screen.findByText("73%", { selector: ".rcard-sum" })).toBeInTheDocument();
  expect(exec).toHaveBeenCalledWith({ Session: "b1" }, "hoststats", "probe", []);
  expect(screen.queryByLabelText("above the warning level")).toBeNull();
  act(() => setOption("hoststats", "warn", 70));
  // A text cue, not colour alone.
  expect((await screen.findAllByLabelText("above the warning level")).length).toBeGreaterThan(0);
});

it("processes is hidden by default and shows when ticked", async () => {
  rail();
  await screen.findByText("Disk usage");
  expect(screen.queryByText("Processes")).toBeNull();
  act(() => setHidden(["hoststats.processes"], false));
  expect(await screen.findByText("Processes")).toBeInTheDocument();
  expect(screen.getByText("node server.js --port 80")).toBeInTheDocument();
});

it("no refresh while tab hidden", async () => {
  useUi.setState({ active: "other" });
  rail();
  await act(() => vi.advanceTimersByTimeAsync(130_000));
  expect(exec).not.toHaveBeenCalled();
  act(() => useUi.setState({ active: "s1" }));
  await waitFor(() => expect(exec).toHaveBeenCalledTimes(1));
  await act(() => vi.advanceTimersByTimeAsync(61_000));
  expect(exec).toHaveBeenCalledTimes(2);
  act(() => useUi.setState({ active: "other" }));
  await act(() => vi.advanceTimersByTimeAsync(130_000));
  expect(exec).toHaveBeenCalledTimes(2);
});

it("stops when the extension is turned off", async () => {
  rail();
  await waitFor(() => expect(exec).toHaveBeenCalledTimes(1));
  act(() => setExtensionOn("hoststats", false));
  await act(() => vi.advanceTimersByTimeAsync(130_000));
  expect(exec).toHaveBeenCalledTimes(1);
});

it("says so on a host without /proc/meminfo", async () => {
  exec.mockResolvedValue(out("@@mem\n@@df\n@@load\n@@ps\n"));
  rail();
  expect((await screen.findAllByText("Not available on this host")).length).toBeGreaterThan(0);
});

it("shows nothing before the session is up", () => {
  rail(session({ state: "connecting", backendId: null }));
  expect(screen.queryByText("Disk usage")).toBeNull();
  expect(exec).not.toHaveBeenCalled();
});

it("processes says so when every CPU value is 0", async () => {
  exec.mockResolvedValue(out(idle));
  rail();
  await screen.findByText("Disk usage");
  act(() => setHidden(["hoststats.processes"], false));
  expect(await screen.findByText("CPU order not available on this host")).toBeInTheDocument();
  expect(screen.queryByText("top 5")).toBeNull();
});

it("a probe error is announced as status", async () => {
  exec.mockRejectedValue(new Error("channel closed"));
  rail();
  expect(await screen.findAllByRole("status")).not.toHaveLength(0);
});

it("a slow probe is never overtaken: the next tick waits for it, then probes again", async () => {
  let first: (v: unknown) => void = () => {};
  exec.mockReturnValueOnce(new Promise((r) => (first = r)));
  rail();
  await waitFor(() => expect(exec).toHaveBeenCalledTimes(1));
  await act(() => vi.advanceTimersByTimeAsync(61_000));
  expect(exec).toHaveBeenCalledTimes(1);
  first(out(busybox));
  expect(await screen.findByText("73%", { selector: ".rcard-sum" })).toBeInTheDocument();
  await act(() => vi.advanceTimersByTimeAsync(61_000));
  expect(exec).toHaveBeenCalledTimes(2);
});

/** The local tab ("This device"): no host, up on backend "b9". */
const localSession = () => {
  const id = useSessions.getState().open({ local: true }, undefined, "s1");
  useSessions.setState((s) => ({
    sessions: { ...s.sessions, [id]: { ...s.sessions[id]!, tab: "s1", state: "up", backendId: "b9" } },
  }));
  return useSessions.getState().sessions[id]!;
};

it("runs on the local tab, on its own session", async () => {
  render(<Rail tabId="s1" hostId={null} session={localSession()} />);
  expect(await screen.findByText("73%", { selector: ".rcard-sum" })).toBeInTheDocument();
  expect(exec).toHaveBeenCalledWith({ Session: "b9" }, "hoststats", "probe", []);
});

it("names this computer on the local tab", async () => {
  exec.mockResolvedValue(out("@@mem\n@@df\n@@load\n@@ps\n"));
  render(<Rail tabId="s1" hostId={null} session={localSession()} />);
  expect((await screen.findAllByText("Not available on this computer")).length).toBeGreaterThan(0);
});

it("Windows: the local tab says not yet and runs nothing", async () => {
  win.on = true;
  render(<Rail tabId="s1" hostId={null} session={localSession()} />);
  expect((await screen.findAllByText("Not available on this computer yet")).length).toBeGreaterThan(0);
  await act(() => vi.advanceTimersByTimeAsync(65_000));
  expect(exec).not.toHaveBeenCalled();
});

it("a probe still in flight makes the next tick skip", async () => {
  exec.mockImplementation(() => new Promise(() => {}));
  useUi.setState({ active: "s1" });
  rail();
  await waitFor(() => expect(exec).toHaveBeenCalledTimes(1));
  await act(() => vi.advanceTimersByTimeAsync(130_000));
  expect(exec).toHaveBeenCalledTimes(1);
});
