import { act, fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";

let emit: (p: unknown) => void = () => {};
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_: string, f: (e: { payload: unknown }) => void) => {
    emit = (p) => f({ payload: p });
    return () => {};
  },
}));
vi.mock("../../bindings", () => ({
  PROMPT_EVENT: "prompt",
  commands: { respondPrompt: vi.fn(async () => null), promptCode: vi.fn(async () => "777888") },
}));
import { commands } from "../../bindings";
import { useUi } from "../../state/ui";
import { dismissAttempt } from "./dismiss";
import { PromptHost } from "./PromptHost";

it("a pending prompt disappears on lock", async () => {
  render(<PromptHost />);
  await act(async () => {
    emit({ prompt_id: "p1", kind: { type: "Passphrase", hop: "h" } });
  });
  expect(screen.getByRole("dialog")).toBeInTheDocument();
  act(() => {
    useUi.setState((s) => ({ locks: s.locks + 1 }));
  });
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("cancelling a connect attempt closes its open prompt and drops its later ones (task R fix 1)", async () => {
  render(<PromptHost />);
  await act(async () => {
    emit({ prompt_id: "a1", kind: { type: "Passphrase", hop: "h" }, attempt: "att-1" });
  });
  expect(screen.getByRole("dialog")).toBeInTheDocument();
  act(() => dismissAttempt("att-1"));
  expect(screen.queryByRole("dialog")).toBeNull();
  await act(async () => {
    emit({ prompt_id: "a2", kind: { type: "Passphrase", hop: "h" }, attempt: "att-1" });
  });
  expect(screen.queryByRole("dialog")).toBeNull();
  // Another attempt's prompt (and one outside any connect) still shows.
  await act(async () => {
    emit({ prompt_id: "a3", kind: { type: "Passphrase", hop: "h" }, attempt: null });
  });
  expect(screen.getByRole("dialog")).toBeInTheDocument();
  expect(commands.respondPrompt).not.toHaveBeenCalledWith("a1", expect.anything());
});

it("drops a malformed prompt payload instead of queueing it", async () => {
  render(<PromptHost />);
  await act(async () => {
    emit({ prompt_id: "p2", kind: { type: "Passphrase" } }); // no hop
    emit({ kind: { type: "Passphrase", hop: "h" } }); // no id
  });
  expect(screen.queryByRole("dialog")).toBeNull();
  await act(async () => {
    emit({ prompt_id: "p3", kind: { type: "Passphrase", hop: "h" } });
  });
  expect(screen.getByRole("dialog")).toBeInTheDocument();
});

const code = (id: string) => ({
  prompt_id: id,
  kind: {
    type: "KeyboardInteractive",
    hop: "h",
    name: "",
    instructions: "",
    prompts: [{ text: "Verification code: ", echo: false, vault_code: "482913", rejected_note: null }],
  },
});

it("a vault code first in line counts down; one that waited does not, and refreshes from the backend", async () => {
  render(<PromptHost />);
  await act(async () => {
    emit(code("k1"));
    emit(code("k2"));
  });
  expect(screen.getByText(/sends in/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Send now" }));
  expect(commands.respondPrompt).toHaveBeenCalledWith("k1", { type: "Answers", value: ["482913"] });
  expect(screen.queryByText(/sends in/)).toBeNull();
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Refresh code" }));
  });
  expect(commands.promptCode).toHaveBeenCalledWith("k2");
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(commands.respondPrompt).toHaveBeenLastCalledWith("k2", { type: "Answers", value: ["777888"] });
});
