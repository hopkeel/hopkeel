import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({ commands: { lastReset: vi.fn(), undoReset: vi.fn() } }));
import { commands } from "../../bindings";
import { UndoReset } from "./UndoReset";

it("undo_reset_shows_after_a_reset_and_puts_the_data_back", async () => {
  const reload = vi.fn();
  vi.stubGlobal("location", { ...window.location, reload });
  vi.mocked(commands.lastReset).mockResolvedValue({ at: 1_765_000_000, until: 1_765_604_800 });
  vi.mocked(commands.undoReset).mockResolvedValue('{"hopkeel.theme":"dark","evil":"x"}');
  render(<UndoReset />);
  expect(await screen.findByText(/^Hopkeel was reset on/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Undo reset" }));
  expect(commands.undoReset).toHaveBeenCalledTimes(1);
  expect(reload).toHaveBeenCalledTimes(1);
  expect(localStorage.getItem("hopkeel.theme")).toBe("dark");
  expect(localStorage.getItem("evil")).toBeNull(); // only Hopkeel's own keys come back
  localStorage.clear();
  vi.unstubAllGlobals();
});

it("nothing_shows_without_a_reset", async () => {
  vi.mocked(commands.lastReset).mockResolvedValue(null);
  const { container } = render(<UndoReset />);
  await Promise.resolve();
  expect(container).toBeEmptyDOMElement();
});
