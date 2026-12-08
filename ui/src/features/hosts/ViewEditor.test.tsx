import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: {
    saveView: vi.fn(async () => "w1"),
    deleteView: vi.fn(async () => null),
  },
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useToasts } from "../../app/toast";
import { useNotices } from "../notify/store";
import { ViewEditor } from "./ViewEditor";

const toastTexts = () => useToasts.getState().list.map((t) => t.text);

beforeEach(() => {
  useToasts.setState({ list: [] });
  useNotices.setState({ items: [] });
  useHosts.setState({ hosts: [], vault: { id: "v", name: "personal" }, vaults: [], refresh: async () => {} });
});

const fill = async () => {
  await userEvent.type(screen.getByLabelText("Name"), "Postgres");
  await userEvent.type(screen.getByLabelText("Query"), "#postgres");
};

it("Save says Saving… (disabled) while it runs, then closes with a Saved toast", async () => {
  let done: (id: string) => void = () => {};
  vi.mocked(commands.saveView).mockImplementationOnce(() => new Promise<string>((r) => (done = r)));
  const onClose = vi.fn();
  render(<ViewEditor view={null} connected={new Set()} onClose={onClose} onSaved={() => {}} />);
  await fill();
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(screen.getByRole("button", { name: "Saving…" })).toBeDisabled();
  await act(async () => done("w1"));
  expect(onClose).toHaveBeenCalled();
  expect(toastTexts()).toEqual(["Saved Postgres"]);
  expect(useNotices.getState().items).toEqual([]);
});

it("a failed save stays open with what was typed, inline, and toasts what failed", async () => {
  vi.mocked(commands.saveView).mockRejectedValueOnce({ kind: "Io", message: "vault is read-only", details: null });
  const onClose = vi.fn();
  render(<ViewEditor view={null} connected={new Set()} onClose={onClose} onSaved={() => {}} />);
  await fill();
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("vault is read-only");
  expect(screen.getByLabelText("Name")).toHaveValue("Postgres");
  expect(onClose).not.toHaveBeenCalled();
  expect(toastTexts()).toEqual(["Couldn't save Postgres: vault is read-only"]);
});
