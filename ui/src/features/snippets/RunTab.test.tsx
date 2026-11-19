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
import { isRunEvent, openRunDialog, startRun, useRuns, type HostRun } from "./runs";

const host = (hostId: string, state: RunState): HostRun => ({ hostId, label: `host-${hostId}`, state, warning: null });
const done = (exit: number | null, output = "", truncated = false): RunState => ({
  type: "Done",
  data: { exit, output, truncated },
});

beforeEach(() => {
  commands.runOnHosts.mockClear();
  useRuns.setState({ runs: [], selected: [], dialog: null });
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
          host("b", { type: "Failed", data: "Connection refused" }),
          host("c", done(2, "oops\n")),
          host("d", done(null, "x", true)),
        ],
      },
    ],
  });
  render(<RunTab />);
  const rows = within(screen.getByRole("table")).getAllByRole("row");
  expect(rows).toHaveLength(5);
  expect(within(rows[1]!).getByText("Exit 0")).toBeInTheDocument();
  expect(within(rows[2]!).getByText("Connection refused")).toBeInTheDocument();
  expect(within(rows[4]!).getByText("Output cut at 1 MiB")).toBeInTheDocument();
  expect(screen.getByRole("status")).toHaveTextContent("4 of 4 finished · 2 failed");
  await userEvent.click(screen.getByRole("button", { name: "Re-run failed" }));
  expect(commands.runOnHosts).toHaveBeenCalledTimes(1);
  expect(commands.runOnHosts).toHaveBeenCalledWith(["b", "c"], "uptime", expect.anything());
});

it("remote output shows escape sequences as visible text, never acting on them", async () => {
  await startRun(["a"], "ls");
  act(() => channels[channels.length - 1]?.onmessage({ host_id: "a", state: done(0, "\x1b[31mred\r\n<b>x</b>") }));
  const { container } = render(<RunTab />);
  expect(container.querySelector(".run-out")?.textContent).toBe("\\x1b[31mred\n<b>x</b>");
  expect(container.querySelector("b")).toBeNull();
});

it("the dialog fills a snippet once and runs it on every host after the explicit confirm", async () => {
  render(<RunDialogHost />);
  openRunDialog(["h1", "h2"]);
  const dialog = await screen.findByRole("dialog");
  await userEvent.selectOptions(await within(dialog).findByLabelText("Snippet"), "s1");
  const svc = within(dialog).getByLabelText("svc");
  await userEvent.clear(svc);
  await userEvent.type(svc, "sshd");
  expect(within(dialog).getByLabelText("Command to run")).toHaveTextContent("systemctl restart sshd");
  expect(commands.runOnHosts).not.toHaveBeenCalled();
  await userEvent.click(within(dialog).getByRole("button", { name: "Run on 2 hosts" }));
  expect(commands.runOnHosts).toHaveBeenCalledWith(["h1", "h2"], "systemctl restart sshd", expect.anything());
  expect(useRuns.getState().runs[0]?.hosts.map((h) => h.state.type)).toEqual(["Queued", "Queued"]);
});

it("channel payloads are checked before they reach the store", () => {
  expect(isRunEvent({ host_id: "a", state: { type: "Done", data: { exit: 0, output: "", truncated: false } } })).toBe(
    true,
  );
  expect(isRunEvent({ host_id: "a", state: { type: "Bogus" } })).toBe(false);
  expect(isRunEvent({ host_id: "a", state: { type: "Failed", data: 3 } })).toBe(false);
  expect(isRunEvent(null)).toBe(false);
});
