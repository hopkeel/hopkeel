import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { RunState } from "../../bindings";

const { commands, channels } = vi.hoisted(() => ({
  channels: [] as { onmessage: (m: unknown) => void }[],
  commands: {
    runOnHosts: vi.fn(async () => "run2"),
    cancelRun: vi.fn(async () => null),
    listSnippets: vi.fn(async () => [{ id: "s1", label: "Restart", body: "systemctl restart {{svc:nginx}}" }]),
    listHosts: vi.fn(async () => []),
  },
}));
vi.mock("../../bindings", () => ({ commands }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
    constructor() {
      channels.push(this);
    }
  },
}));
import { RunDialogHost } from "./RunDialog";
import { RunTab } from "./RunTab";
import { useHosts } from "../../state/hosts";
import { isRunEvent, openRunDialog, startRun, useRuns, type HostRun } from "./runs";

const host = (hostId: string, state: RunState): HostRun => ({ hostId, label: `host-${hostId}`, state, warning: null });
const done = (exit: number | null, output = "", truncated = false, signal: string | null = null): RunState => ({
  type: "Done",
  data: { exit, signal, output, truncated },
});
const failed = (data: string): RunState => ({ type: "Failed", data });
const last = () => channels[channels.length - 1];

beforeEach(() => {
  commands.runOnHosts.mockClear();
  useRuns.setState({ runs: [], selected: [], dialog: null });
  useHosts.setState({ hosts: [] });
});

it("RunTab Re-run failed resubmits only failed ids", async () => {
  useRuns.setState({
    runs: [
      {
        key: 1,
        runId: "run1",
        command: "uptime",
        error: null,
        hosts: [
          host("a", done(0, "up 3 days\n")),
          host("b", failed("Connection refused")),
          host("c", done(2, "oops\n")),
          host("d", done(null, "x", true)),
          host("e", done(null, "", false, "TERM")),
          host("f", failed("connection lost")),
        ],
      },
    ],
  });
  render(<RunTab />);
  const rows = within(screen.getByRole("table")).getAllByRole("row");
  expect(rows).toHaveLength(7);
  expect(within(rows[1]!).getByText("Exit 0")).toBeInTheDocument();
  expect(within(rows[2]!).getByText("Connection refused")).toBeInTheDocument();
  expect(within(rows[4]!).getByText("Output cut at 1 MiB")).toBeInTheDocument();
  expect(within(rows[5]!).getByText("Ended by signal TERM")).toBeInTheDocument();
  expect(screen.getByText("6 of 6 finished · 2 failed")).toBeInTheDocument();
  // P35: hosts that ran the command (any exit, a signal, cut output) are not re-run.
  await userEvent.click(screen.getByRole("button", { name: "Re-run failed" }));
  expect(commands.runOnHosts).toHaveBeenCalledTimes(1);
  expect(commands.runOnHosts).toHaveBeenCalledWith(["b", "f"], "uptime", expect.anything());
});

it("Run again… reopens the dialog with the command and every host, and still needs the click", async () => {
  useRuns.setState({
    runs: [
      { key: 1, runId: "r", command: "echo {{x}}", error: null, hosts: [host("a", done(0)), host("b", failed("no"))] },
    ],
  });
  render(
    <>
      <RunTab />
      <RunDialogHost />
    </>,
  );
  await userEvent.click(screen.getByRole("button", { name: "Run again…" }));
  const dialog = await screen.findByRole("dialog");
  // P36: a typed command runs as typed; `{{x}}` is not a variable here.
  expect(within(dialog).getByLabelText("Command to run")).toHaveTextContent("echo {{x}}");
  expect(within(dialog).queryByLabelText("x")).toBeNull();
  expect(commands.runOnHosts).not.toHaveBeenCalled();
  await userEvent.click(within(dialog).getByRole("button", { name: "Run on 2 hosts" }));
  expect(commands.runOnHosts).toHaveBeenCalledWith(["a", "b"], "echo {{x}}", expect.anything());
});

it("remote output shows control, bidi and zero-width characters as visible text, never acting on them", async () => {
  await startRun(["a"], "ls");
  act(() => last()?.onmessage({ host_id: "a", state: done(0, "\x1b[31mred\r\n<b>x</b>\u202Eevil\u200B") }));
  const { container } = render(<RunTab />);
  // Not rendered until the row is opened.
  expect(container.querySelector(".run-out")).toBeNull();
  await userEvent.click(screen.getByText(/characters/));
  expect(container.querySelector(".run-out")?.textContent).toBe("\\x1b[31mred\n<b>x</b>\\u202eevil\\u200b");
  expect(container.querySelector("b")).toBeNull();
});

it("the dialog fills a snippet once, names the hosts, and runs only on the explicit click (Enter does nothing)", async () => {
  useHosts.setState({ hosts: Array.from({ length: 12 }, (_, i) => ({ id: `h${i}`, label: `web-${i}` })) as never });
  render(<RunDialogHost />);
  const ids = Array.from({ length: 12 }, (_, i) => `h${i}`);
  act(() => openRunDialog(ids));
  const dialog = await screen.findByRole("dialog");
  expect(within(dialog).getByLabelText("Target hosts")).toHaveTextContent(/^On: web-0, .*web-9 and 2 more$/);
  await userEvent.selectOptions(await within(dialog).findByLabelText("Snippet"), "s1");
  const svc = within(dialog).getByLabelText("svc");
  await userEvent.clear(svc);
  await userEvent.type(svc, "sshd{Enter}");
  expect(commands.runOnHosts).not.toHaveBeenCalled();
  expect(screen.getByRole("dialog")).toBeInTheDocument();
  expect(within(dialog).getByLabelText("Command to run")).toHaveTextContent("systemctl restart sshd");
  await userEvent.click(within(dialog).getByRole("button", { name: "Run on 12 hosts" }));
  expect(commands.runOnHosts).toHaveBeenCalledWith(ids, "systemctl restart sshd", expect.anything());
  expect(
    useRuns
      .getState()
      .runs[0]?.hosts.map((h) => h.label)
      .slice(0, 2),
  ).toEqual(["web-0", "web-1"]);
});

it("Clear finished drops ended runs; past 10 runs only finished ones drop off (T13)", async () => {
  const chans: ReturnType<typeof last>[] = [];
  for (let i = 0; i < 12; i++) {
    await startRun(["a"], `echo ${i}`);
    chans.push(last());
  }
  expect(useRuns.getState().runs.map((r) => r.command)[0]).toBe("echo 11");
  // All twelve are still running: none is dropped.
  expect(useRuns.getState().runs).toHaveLength(12);
  act(() => chans.forEach((c) => c?.onmessage({ host_id: "a", state: done(0) })));
  await startRun(["a"], "echo 12");
  expect(useRuns.getState().runs).toHaveLength(10);
  act(() => last()?.onmessage({ host_id: "a", state: done(0) }));
  render(<RunTab />);
  await userEvent.click(screen.getByRole("button", { name: "Clear finished" }));
  expect(useRuns.getState().runs).toHaveLength(0);
});

it("channel payloads are checked in full before they reach the store", () => {
  const ev = (state: unknown) => isRunEvent({ host_id: "a", state });
  expect(ev(done(0))).toBe(true);
  expect(ev(done(null, "", false, "TERM"))).toBe(true);
  expect(ev({ type: "Running", data: { warning: null } })).toBe(true);
  expect(ev({ type: "Running", data: { warning: 3 } })).toBe(false);
  expect(ev({ type: "Running" })).toBe(false);
  expect(ev({ type: "Done", data: { exit: "0", signal: null, output: "", truncated: false } })).toBe(false);
  expect(ev({ type: "Done", data: { exit: 0, output: "", truncated: false } })).toBe(false);
  expect(ev({ type: "Bogus" })).toBe(false);
  expect(ev({ type: "Failed", data: 3 })).toBe(false);
  expect(isRunEvent(null)).toBe(false);
});

it("A-08 header: Cancel and Copy all icon-only, Re-run failed text, Run again… icon + text; status cells icon + text", () => {
  useRuns.setState({
    runs: [
      {
        key: 1,
        runId: "run1",
        command: "uptime",
        error: null,
        hosts: [
          host("a", done(0)),
          host("b", failed("Connection refused")),
          host("c", { type: "Running", data: { warning: null } }),
        ],
      },
    ],
  });
  render(<RunTab />);
  for (const n of ["Cancel run uptime", "Copy all output of uptime"]) {
    const b = screen.getByRole("button", { name: n });
    expect(b).toHaveTextContent("");
    expect(b).toHaveAttribute("title", n);
    expect(b.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
  }
  expect(screen.getByRole("button", { name: "Cancel run uptime" }).querySelector("rect")).toHaveAttribute(
    "fill",
    "currentColor",
  );
  // The copy result's live region is mounted before any copy, so the first result is announced.
  expect(screen.getAllByRole("status").some((s) => s.textContent === "")).toBe(true);
  const rerun = screen.getByRole("button", { name: "Re-run failed" });
  expect(rerun).toHaveTextContent("Re-run failed");
  expect(rerun.querySelector("svg")).toBeNull();
  const again = screen.getByRole("button", { name: "Run again…" });
  expect(again).toHaveTextContent("Run again…");
  expect(again.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
  const rows = within(screen.getByRole("table")).getAllByRole("row");
  const cell = (i: number, text: string) => {
    const s = within(rows[i]!).getByText(text);
    expect(s.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
    return s;
  };
  expect(cell(1, "Exit 0").querySelector("path")).toHaveAttribute("d", "M3 8.5 6.5 12 13 4.5");
  expect(cell(2, "Connection refused").querySelector("path")).toHaveAttribute("d", "M4 4l8 8M12 4l-8 8");
  expect(cell(3, "Running…").querySelector("svg")).toHaveClass("status-spin");
});

it("a run's host row edits that host while it exists (its ⋯ and its context menu)", async () => {
  const { useUi } = await import("../../state/ui");
  const { host: saved } = await import("../../extensions/testManifest");
  useHosts.setState({
    hosts: [saved({ id: "a", label: "host-a" })],
    vaults: [{ id: "v", role: "owner", read_only: false } as never], // why: only id, role and read_only are read
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null });
  useRuns.setState({
    runs: [{ key: 1, runId: "r", command: "uptime", error: null, hosts: [host("a", done(0)), host("gone", done(0))] }],
  });
  render(<RunTab />);
  await userEvent.click(screen.getByRole("button", { name: "Actions for host-a" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "a", folder: [] });
  expect(screen.queryByRole("button", { name: "Actions for host-gone" })).toBeNull();
});
