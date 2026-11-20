import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: {
    checkFolderName: vi.fn(async (n: string) => {
      if (n.toLowerCase() === "aux")
        return Promise.reject({
          kind: "InvalidInput",
          message: `The folder name "${n}" is a name Windows reserves; choose another name.`,
          details: null,
        });
      return null;
    }),
  },
}));
import { commands } from "../../bindings";
import { useFolderNameCheck } from "./useFolderNameCheck";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

const settle = () =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(300);
  });

it("asks core after a pause and shows a refused name's reason in place", async () => {
  const { result, rerender } = renderHook(({ names }) => useFolderNameCheck(names), {
    initialProps: { names: ["a"] },
  });
  rerender({ names: ["au"] });
  rerender({ names: ["aux"] });
  expect(result.current).toBeNull();
  await settle();
  // Debounced: only the last name went to core.
  expect(commands.checkFolderName).toHaveBeenCalledTimes(1);
  expect(result.current).toMatch(/Windows reserves/);
  rerender({ names: ["auxiliary"] });
  // A reason for an older name is not shown for the new one.
  expect(result.current).toBeNull();
  await settle();
  expect(result.current).toBeNull();
});

it("checks each segment of a nested name, and nothing for none", async () => {
  vi.mocked(commands.checkFolderName).mockClear();
  const { result } = renderHook(() => useFolderNameCheck(["prod", "aux"]));
  await settle();
  expect(commands.checkFolderName).toHaveBeenCalledTimes(2);
  expect(result.current).toMatch(/"aux"/);
  renderHook(() => useFolderNameCheck([]));
  await settle();
  expect(commands.checkFolderName).toHaveBeenCalledTimes(2);
});
