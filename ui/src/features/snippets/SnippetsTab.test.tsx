import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

const { saveSnippet, deleteSnippet, fake } = vi.hoisted(() => {
  const d: { store: { id: string; label: string; body: string }[] } = { store: [] };
  return {
    fake: d,
    deleteSnippet: vi.fn(async () => {
      throw { kind: "Conflict", message: "the snippet is the startup snippet of host web" };
    }),
    saveSnippet: vi.fn(async (f: { id: string | null; label: string; body: string }) => {
      d.store = [...d.store, { id: "n1", label: f.label, body: f.body }];
      return "n1";
    }),
  };
});
vi.mock("../../bindings", () => ({
  commands: {
    listSnippets: async () => fake.store,
    saveSnippet,
    deleteSnippet,
  },
}));
import { SnippetsTab } from "./SnippetsTab";

it("teaches the feature when empty, saves a snippet, and shows a refused delete", async () => {
  render(<SnippetsTab />);
  expect(await screen.findByText(/Save a command once/)).toBeInTheDocument();
  await userEvent.type(screen.getByLabelText("Name"), "Hello");
  await userEvent.type(screen.getByLabelText("Text"), "echo hi");
  await userEvent.click(screen.getByRole("button", { name: "Create snippet" }));
  expect(saveSnippet).toHaveBeenCalledWith({ id: null, label: "Hello", body: "echo hi" });
  expect(await screen.findByRole("button", { name: "Hello" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Delete" }));
  // Asked first (ui-a M4).
  const dlg = await screen.findByRole("dialog", { name: "Delete snippet Hello?" });
  expect(deleteSnippet).not.toHaveBeenCalled();
  await userEvent.click(within(dlg).getByRole("button", { name: "Delete" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("startup snippet of host web");
});
