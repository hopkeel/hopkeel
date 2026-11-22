import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const { sessionWrite, listSnippets } = vi.hoisted(() => ({
  sessionWrite: vi.fn(async (_id: string, _b: number[]) => {}),
  listSnippets: vi.fn(async () => [] as { id: string; label: string; body: string; vault_id: string }[]),
}));
vi.mock("../../bindings", () => ({ commands: { sessionWrite, listSnippets } }));
import { useSessions, type Session } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { FillHost } from "./FillDialog";
import { StartupAsk } from "./StartupAsk";
import { runInActive, runSnippet, runStartup, useFill, useStartupAsk } from "./run";

const text = (call: [string, number[]] | undefined) => new TextDecoder().decode(new Uint8Array(call?.[1] ?? []));

beforeEach(() => {
  sessionWrite.mockClear();
  useFill.setState({ pending: [] });
  useStartupAsk.setState({ asks: {} });
  useSessions.setState({ sessions: { t1: { tab: "t1", state: "up", backendId: "b1" } as Session } });
  useUi.setState({ active: "t1" });
});

it("Run snippet with vars opens FillDialog then writes filled text", async () => {
  render(<FillHost />);
  act(() => runInActive({ id: "s", label: "Tail", body: "tail -n {{n:50}} {{file}}", vault_id: "v" }));
  expect(sessionWrite).not.toHaveBeenCalled();
  await userEvent.type(await screen.findByLabelText("file"), "/var/log/x");
  await userEvent.click(screen.getByRole("button", { name: "Run" }));
  expect(sessionWrite).toHaveBeenCalledTimes(1);
  expect(sessionWrite.mock.calls[0]?.[0]).toBe("b1");
  expect(text(sessionWrite.mock.calls[0])).toBe("tail -n 50 /var/log/x");
});

it("a snippet without vars is written at once, and not when no terminal is active", () => {
  runInActive({ id: "s", label: "Hi", body: "echo hi\n", vault_id: "v" });
  expect(text(sessionWrite.mock.calls[0])).toBe("echo hi\n");
  useUi.setState({ active: "hosts" });
  runInActive({ id: "s", label: "Hi", body: "echo hi", vault_id: "v" });
  expect(sessionWrite).toHaveBeenCalledTimes(1);
});

it("startup writes defaults without asking, and asks in its pane when a var has no default", async () => {
  render(<StartupAsk sessionId="t1" />);
  listSnippets.mockResolvedValueOnce([{ id: "s", label: "A", body: "cd {{d:/srv}}", vault_id: "v" }]);
  await runStartup("s", "b1", "t1");
  expect(text(sessionWrite.mock.calls[0])).toBe("cd /srv");
  listSnippets.mockResolvedValueOnce([{ id: "s", label: "A", body: "cd {{d}}", vault_id: "v" }]);
  await runStartup("s", "b1", "t1");
  expect(await screen.findByRole("dialog")).toBeInTheDocument();
  expect(sessionWrite).toHaveBeenCalledTimes(1);
});

it("startup is dropped when the attempt is no longer live", async () => {
  render(<StartupAsk sessionId="t1" />);
  listSnippets.mockResolvedValueOnce([{ id: "s", label: "A", body: "cd /srv", vault_id: "v" }]);
  await runStartup("s", "b1", "t1", () => false);
  listSnippets.mockResolvedValueOnce([{ id: "s", label: "A", body: "cd {{d}}", vault_id: "v" }]);
  await runStartup("s", "b1", "t1", () => false);
  expect(sessionWrite).not.toHaveBeenCalled();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("two fill requests are shown one at a time, in order", async () => {
  render(<FillHost />);
  act(() => {
    runSnippet({ id: "a", label: "First", body: "a {{x}}", vault_id: "v" }, "b1");
    runSnippet({ id: "b", label: "Second", body: "b {{y}}", vault_id: "v" }, "b2");
  });
  expect(await screen.findByRole("dialog", { name: "First" })).toBeInTheDocument();
  expect(screen.queryByRole("dialog", { name: "Second" })).toBeNull();
  await userEvent.type(screen.getByLabelText("x"), "1");
  await userEvent.click(screen.getByRole("button", { name: "Run" }));
  expect(await screen.findByRole("dialog", { name: "Second" })).toBeInTheDocument();
  expect(text(sessionWrite.mock.calls[0])).toBe("a 1");
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(sessionWrite).toHaveBeenCalledTimes(1);
});
