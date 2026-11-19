import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const { sessionWrite, listSnippets } = vi.hoisted(() => ({
  sessionWrite: vi.fn(async (_id: string, _b: number[]) => {}),
  listSnippets: vi.fn(async () => [] as { id: string; label: string; body: string }[]),
}));
vi.mock("../../bindings", () => ({ commands: { sessionWrite, listSnippets } }));
import { useSessions, type Session } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { FillHost } from "./FillDialog";
import { runInActive, runSnippet, runStartup } from "./run";

const text = (call: [string, number[]] | undefined) => new TextDecoder().decode(new Uint8Array(call?.[1] ?? []));

beforeEach(() => {
  sessionWrite.mockClear();
  useSessions.setState({ sessions: { t1: { state: "up", backendId: "b1" } as Session } });
  useUi.setState({ active: "t1" });
});

it("Run snippet with vars opens FillDialog then writes filled text", async () => {
  render(<FillHost />);
  act(() => runInActive({ id: "s", label: "Tail", body: "tail -n {{n:50}} {{file}}" }));
  expect(sessionWrite).not.toHaveBeenCalled();
  await userEvent.type(await screen.findByLabelText("file"), "/var/log/x");
  await userEvent.click(screen.getByRole("button", { name: "Run" }));
  expect(sessionWrite).toHaveBeenCalledTimes(1);
  expect(sessionWrite.mock.calls[0]?.[0]).toBe("b1");
  expect(text(sessionWrite.mock.calls[0])).toBe("tail -n 50 /var/log/x");
});

it("a snippet without vars is written at once, and not when no terminal is active", () => {
  runInActive({ id: "s", label: "Hi", body: "echo hi\n" });
  expect(text(sessionWrite.mock.calls[0])).toBe("echo hi\n");
  useUi.setState({ active: "hosts" });
  runInActive({ id: "s", label: "Hi", body: "echo hi" });
  expect(sessionWrite).toHaveBeenCalledTimes(1);
});

it("startup writes defaults without asking, and asks when a var has no default", async () => {
  render(<FillHost />);
  listSnippets.mockResolvedValueOnce([{ id: "s", label: "A", body: "cd {{d:/srv}}" }]);
  await runStartup("s", "b1");
  expect(text(sessionWrite.mock.calls[0])).toBe("cd /srv");
  listSnippets.mockResolvedValueOnce([{ id: "s", label: "A", body: "cd {{d}}" }]);
  await runStartup("s", "b1");
  expect(await screen.findByRole("dialog")).toBeInTheDocument();
  expect(sessionWrite).toHaveBeenCalledTimes(1);
  runSnippet({ id: "z", label: "z", body: "x" }, "b1");
});
