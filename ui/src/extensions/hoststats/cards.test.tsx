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
const win = vi.hoisted(() => ({ on: false, mac: false }));
vi.mock("../../app/platform", async (orig: () => Promise<Record<string, unknown>>) => ({
  ...(await orig()),
  get IS_WINDOWS() {
    return win.on;
  },
  get IS_MAC() {
    return win.mac;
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
  win.mac = false;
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
  expect(screen.getByText("73%", { selector: ".rcard-sum" })).not.toHaveAttribute("data-tone");
  expect(screen.queryByText(/ above /)).toBeNull();
  act(() => setOption("hoststats", "warn", 70));
  // A text cue, not colour alone.
  expect(await screen.findByText(/above 70%$/)).toHaveTextContent("/ above 70%");
  expect(screen.getByText("73%", { selector: ".rcard-sum" })).toHaveAttribute("data-tone", "warn");
});

/** A df section with these (mount, used %) rows of a 100 GB disk each. */
const probe = (mounts: [string, number][]) =>
  busybox.replace(
    /@@df\n[^@]*/,
    `@@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n${mounts
      .map(([m, p], i) => `/dev/sd${String.fromCharCode(97 + i)}1 104857600 ${p * 1048576} 0 ${p}% ${m}`)
      .join("\n")}\n`,
  );

it("disk card: one ring for the shown mounts, a segment each, then a bar each in the same colour (P105)", async () => {
  exec.mockResolvedValue(
    out(
      probe([
        ["/", 45],
        ["/srv", 96],
        ["/boot", 23],
        ["/a", 10],
        ["/b", 5],
        ["/c", 1],
      ]),
    ),
  );
  rail();
  // The five shown mounts: 179 GB of 500 GB; /c (the sixth) is left out of both ring and bars.
  const ring = await screen.findByRole("img", { name: "All disks 36% used" });
  expect(screen.getByText("5 disks")).toBeInTheDocument();
  expect(screen.getByText("179 GB of 500 GB used")).toBeInTheDocument();
  expect(ring.querySelector("text")).toHaveAttribute("y", "40");
  const arcs = [...ring.querySelectorAll(".hs-arc")];
  // Colours go by mount name (/, /a, /b, /boot, /srv), not fullness, so they stay put when the order changes.
  expect(arcs.map((a) => a.getAttribute("data-c"))).toEqual(["4", "0", "3", "1", "2"]);
  // Each segment starts where the one before it ends: /srv is 96/500 of the circle.
  const C = 2 * Math.PI * 28;
  expect(arcs[0]).toHaveAttribute("stroke-dashoffset", "0.0");
  expect(arcs[1]).toHaveAttribute("stroke-dashoffset", (-(C * 96) / 500).toFixed(1));
  // A mount past the warn level is ringed outside its segment, not only named in text.
  const flags = [...ring.querySelectorAll(".hs-flag")];
  expect(flags).toHaveLength(1);
  expect(flags[0]).toHaveAttribute("data-level", "crit");
  expect(flags[0]).toHaveAttribute("stroke-dashoffset", "0.0");
  expect(flags[0]).toHaveAttribute("stroke-dasharray", arcs[0]?.getAttribute("stroke-dasharray"));
  // Red for the fullest mount at 95 % or more, named so the total ring is not mistaken for it.
  expect(screen.getByText(/above 80%$/)).toHaveAttribute("data-level", "crit");
  expect(screen.getByText(/above 80%$/)).toHaveTextContent("/srv above 80%");
  expect(screen.getByText("96%", { selector: ".rcard-sum" })).toHaveAttribute("data-tone", "danger");
  const bars = screen.getAllByRole("progressbar");
  expect(bars.map((b) => b.getAttribute("aria-label"))).toEqual([
    "/srv disk usage",
    "/ disk usage",
    "/boot disk usage",
    "/a disk usage",
    "/b disk usage",
  ]);
  expect(bars[0]).toHaveAttribute("aria-valuenow", "96");
  expect(bars.map((b) => b.firstElementChild?.getAttribute("data-c"))).toEqual(["4", "0", "3", "1", "2"]);
  expect(bars.map((b) => b.getAttribute("data-level"))).toEqual(["crit", "ok", "ok", "ok", "ok"]);
  expect(bars.map((b) => b.firstElementChild?.getAttribute("data-level"))).toEqual(["crit", "ok", "ok", "ok", "ok"]);
  expect(screen.getByText("96 / 100 GB")).toHaveAttribute("data-level", "crit");
  // P118: Main.dc.html's "412 / 500 GB", whole GB from 10 up.
  expect(screen.getByText("45 / 100 GB")).toBeInTheDocument();
});

it("disk card: one mount below the warn level is plain", async () => {
  exec.mockResolvedValue(out(probe([["/", 41]])));
  rail();
  const ring = await screen.findByRole("img", { name: "All disks 41% used" });
  expect(ring.querySelectorAll(".hs-arc")).toHaveLength(1);
  expect(ring.querySelectorAll(".hs-flag")).toHaveLength(0);
  expect(screen.getAllByRole("progressbar")).toHaveLength(1);
  expect(screen.queryByText(/ above /)).toBeNull();
});

it("processes is hidden by default and shows when ticked", async () => {
  rail();
  await screen.findByText("Disk usage");
  expect(screen.queryByText("Processes")).toBeNull();
  act(() => setHidden(["hoststats.processes"], false));
  expect(await screen.findByText("Processes")).toBeInTheDocument();
  // P118: the program as the key, "41% cpu" as the value, the masked command line as the title.
  const row = screen.getByText("41% cpu").closest(".kv");
  expect(row).toHaveTextContent(/^node41% cpu$/);
  expect(row).toHaveAttribute("title", "node server.js --port 80");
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

it.each([
  ["macOS", "mac"],
  ["Windows", "on"],
] as const)("P122, %s: the local tab shows no Host Stats card and polls nothing", async (_os, flag) => {
  win[flag] = true;
  setHidden(["hoststats.processes"], false);
  render(<Rail tabId="s1" hostId={null} session={localSession()} />);
  await act(() => vi.advanceTimersByTimeAsync(65_000));
  for (const t of ["Disk usage", "Memory", "Processes"]) expect(screen.queryByText(t)).toBeNull();
  expect(screen.queryByText(/Not available on this computer/)).toBeNull();
  expect(exec).not.toHaveBeenCalled();
});

it("P122: a saved host's cards on macOS are unchanged", async () => {
  win.mac = true;
  rail();
  expect(await screen.findByText("73%", { selector: ".rcard-sum" })).toBeInTheDocument();
});

it("a probe still in flight makes the next tick skip", async () => {
  exec.mockImplementation(() => new Promise(() => {}));
  useUi.setState({ active: "s1" });
  rail();
  await waitFor(() => expect(exec).toHaveBeenCalledTimes(1));
  await act(() => vi.advanceTimersByTimeAsync(130_000));
  expect(exec).toHaveBeenCalledTimes(1);
});

it("disk sizes: one decimal below 10, MB under 1 GB (P118)", async () => {
  exec.mockResolvedValue(
    out(
      busybox.replace(
        /@@df\n[^@]*/,
        "@@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n" +
          "/dev/sda1 1048576 209715 838861 20% /boot\n/dev/sdb1 997376 303104 694272 30% /efi\n",
      ),
    ),
  );
  rail();
  expect(await screen.findByText("0.2 / 1 GB")).toBeInTheDocument();
  expect(screen.getByText("296 / 974 MB")).toBeInTheDocument();
  // The ring sums both mounts: 512819 of 2045952 KB.
  expect(screen.getByText("0.5 GB of 2 GB used")).toBeInTheDocument();
});
