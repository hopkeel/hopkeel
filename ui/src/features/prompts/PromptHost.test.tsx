import { act, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";

let emit: (p: unknown) => void = () => {};
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_: string, f: (e: { payload: unknown }) => void) => {
    emit = (p) => f({ payload: p });
    return () => {};
  },
}));
vi.mock("../../bindings", () => ({ PROMPT_EVENT: "prompt", commands: { respondPrompt: vi.fn(async () => null) } }));
import { useUi } from "../../state/ui";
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
