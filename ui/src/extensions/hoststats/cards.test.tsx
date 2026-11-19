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
import busybox from "./fixtures/busybox.txt?raw";
import { resetStats } from "./cards";
import { HOST_STATS } from "./index";

const exec = vi.hoisted(() => vi.fn());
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
  expect(document.querySelector(".kv .warn-text")).toBeNull();
  act(() => setOption("hoststats", "warn", 70));
  expect(await screen.findAllByText("73%", { selector: ".warn-text" })).not.toHaveLength(0);
});

it("processes is hidden by default and shows when ticked", async () => {
  rail();
  await screen.findByText("Disk usage");
  expect(screen.queryByText("Processes")).toBeNull();
  act(() => setHidden(["hoststats.processes"], false));
  expect(await screen.findByText("Processes")).toBeInTheDocument();
  expect(screen.getAllByText(/sshd\.pam/).length).toBeGreaterThan(0);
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
