import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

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
import { useHosts } from "../../state/hosts";
import { useToasts } from "../../app/toast";
import { useNotices } from "../notify/store";

const toasts = () => useToasts.getState().list.map((t) => [t.text, t.failed]);
beforeEach(() => useToasts.setState({ list: [] }));

it("teaches the feature when empty, saves a snippet, and shows a refused delete", async () => {
  useHosts.setState({ vault: { id: "v", name: "personal" } });
  render(<SnippetsTab />);
  expect(await screen.findByText(/Save a command once/)).toBeInTheDocument();
  await userEvent.type(screen.getByLabelText("Name"), "Hello");
  await userEvent.type(screen.getByLabelText("Text"), "echo hi");
  await userEvent.click(screen.getByRole("button", { name: "Create snippet" }));
  expect(saveSnippet).toHaveBeenCalledWith({ id: null, vault_id: "v", label: "Hello", body: "echo hi" });
  expect(await screen.findByRole("button", { name: "Hello" })).toBeInTheDocument();
  expect(toasts()).toEqual([["Saved Hello", false]]);
  await userEvent.click(screen.getByRole("button", { name: "Delete" }));
  // Asked first (ui-a M4).
  const dlg = await screen.findByRole("dialog", { name: "Delete snippet Hello?" });
  expect(deleteSnippet).not.toHaveBeenCalled();
  await userEvent.click(within(dlg).getByRole("button", { name: "Delete" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("startup snippet of host web");
  expect(toasts()).toContainEqual(["Couldn't delete Hello: the snippet is the startup snippet of host web", true]);
  expect(useNotices.getState().items).toEqual([]);
});

it("a snippet's context menu offers Edit and Delete…, which asks first (A-09)", async () => {
  fake.store = [
    { id: "a", label: "Alpha", body: "a" },
    { id: "b", label: "Beta", body: "b" },
  ];
  render(<SnippetsTab />);
  fireEvent.contextMenu(await screen.findByRole("button", { name: "Beta" }));
  const menu = await screen.findByRole("menu", { name: "Actions for snippet Beta" });
  expect(
    within(menu)
      .getAllByRole("menuitem")
      .map((i) => i.textContent),
  ).toEqual(["Edit…", "Delete…"]);
  await userEvent.click(within(menu).getByRole("menuitem", { name: "Delete…" }));
  expect(await screen.findByRole("dialog", { name: "Delete snippet Beta?" })).toBeInTheDocument();
  // Behind the dialog, the editor shows the snippet the menu was for.
  expect(document.querySelector("form.editor h2")).toHaveTextContent("Beta");
});

it("Edit snippet… from elsewhere selects that snippet in its editor", async () => {
  const { useUi } = await import("../../state/ui");
  fake.store = [
    { id: "s1", label: "uptime", body: "uptime" },
    { id: "s2", label: "disk", body: "df -h" },
  ];
  useUi.setState({ itemFocus: { kind: "snippet", id: "s2" } });
  render(<SnippetsTab />);
  expect(await screen.findByRole("button", { name: "disk" })).toHaveAttribute("aria-current", "true");
  expect(screen.getByLabelText("Text")).toHaveValue("df -h");
  expect(useUi.getState().itemFocus).toBeNull();
});

it("Edit snippet… from elsewhere asks before replacing a dirty draft, as the host editor does (review I1)", async () => {
  const { showItem, useUi } = await import("../../state/ui");
  fake.store = [
    { id: "s1", label: "uptime", body: "uptime" },
    { id: "s2", label: "disk", body: "df -h" },
  ];
  useUi.setState({ itemFocus: null });
  render(<SnippetsTab />);
  await userEvent.click(await screen.findByRole("button", { name: "uptime" }));
  const text = screen.getByLabelText("Text");
  await userEvent.type(text, " -p");
  act(() => showItem("snippet", "s2"));
  const ask = await screen.findByRole("dialog", { name: "Discard your changes to uptime?" });
  await userEvent.click(within(ask).getByRole("button", { name: "Keep editing" }));
  expect(screen.getByLabelText("Text")).toHaveValue("uptime -p");
  expect(screen.getByRole("button", { name: "uptime" })).toHaveAttribute("aria-current", "true");
  act(() => showItem("snippet", "s2"));
  await userEvent.click(
    within(await screen.findByRole("dialog", { name: "Discard your changes to uptime?" })).getByRole("button", {
      name: "Discard",
    }),
  );
  expect(screen.getByLabelText("Text")).toHaveValue("df -h");
  // A clean editor switches without asking.
  act(() => showItem("snippet", "s1"));
  expect(await screen.findByLabelText("Text")).toHaveValue("uptime");
  expect(screen.queryByRole("dialog")).toBeNull();
});

// Re-review I1: every switch inside the tab asks before dropping a dirty draft, with the same confirm.
const dirtyUptime = async () => {
  fake.store = [
    { id: "s1", label: "uptime", body: "uptime" },
    { id: "s2", label: "disk", body: "df -h" },
  ];
  render(<SnippetsTab />);
  await userEvent.click(await screen.findByRole("button", { name: "uptime" }));
  await userEvent.type(screen.getByLabelText("Text"), " -p");
};
const keepThenDiscard = async (again: () => Promise<void>, after: () => void) => {
  await userEvent.click(
    within(await screen.findByRole("dialog", { name: "Discard your changes to uptime?" })).getByRole("button", {
      name: "Keep editing",
    }),
  );
  expect(screen.getByLabelText("Text")).toHaveValue("uptime -p");
  await again();
  await userEvent.click(
    within(await screen.findByRole("dialog", { name: "Discard your changes to uptime?" })).getByRole("button", {
      name: "Discard",
    }),
  );
  after();
};

it("a row click asks before replacing a dirty draft", async () => {
  await dirtyUptime();
  const click = () => userEvent.click(screen.getByRole("button", { name: "disk" }));
  await click();
  await keepThenDiscard(click, () => expect(screen.getByLabelText("Text")).toHaveValue("df -h"));
});

it("New snippet asks before replacing a dirty draft", async () => {
  await dirtyUptime();
  const click = () => userEvent.click(screen.getByRole("button", { name: "New snippet" }));
  await click();
  await keepThenDiscard(click, () => expect(screen.getByLabelText("Text")).toHaveValue(""));
});

it("a row's Edit… asks before replacing a dirty draft", async () => {
  await dirtyUptime();
  const edit = async () => {
    fireEvent.contextMenu(screen.getByRole("button", { name: "disk" }));
    await userEvent.click(await screen.findByRole("menuitem", { name: "Edit…" }));
  };
  await edit();
  await keepThenDiscard(edit, () => expect(screen.getByLabelText("Text")).toHaveValue("df -h"));
});

it("a row's Delete… asks before replacing a dirty draft, then asks to delete that snippet", async () => {
  await dirtyUptime();
  const del = async () => {
    fireEvent.contextMenu(screen.getByRole("button", { name: "disk" }));
    await userEvent.click(await screen.findByRole("menuitem", { name: "Delete…" }));
  };
  await del();
  await keepThenDiscard(del, () => expect(screen.getByLabelText("Text")).toHaveValue("df -h"));
  expect(await screen.findByRole("dialog", { name: /disk/ })).toBeInTheDocument();
});

it("a dirty new snippet asks too", async () => {
  fake.store = [{ id: "s1", label: "uptime", body: "uptime" }];
  render(<SnippetsTab />);
  await userEvent.type(await screen.findByLabelText("Name"), "draft");
  await userEvent.click(screen.getByRole("button", { name: "uptime" }));
  await userEvent.click(
    within(await screen.findByRole("dialog", { name: "Discard your changes to the new snippet?" })).getByRole(
      "button",
      { name: "Keep editing" },
    ),
  );
  expect(screen.getByLabelText("Name")).toHaveValue("draft");
});

it("Save says Saving… (disabled) until the save settles; a refused value stays inline with no toast", async () => {
  useToasts.setState({ list: [] });
  fake.store = [{ id: "s1", label: "uptime", body: "uptime" }];
  let fail: (e: unknown) => void = () => {};
  saveSnippet.mockImplementationOnce(() => new Promise((_, r) => (fail = r)));
  render(<SnippetsTab />);
  await userEvent.click(await screen.findByRole("button", { name: "uptime" }));
  await userEvent.type(screen.getByLabelText("Name"), "-2");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(screen.getByRole("button", { name: "Saving…" })).toBeDisabled();
  await act(async () => fail({ kind: "InvalidInput", message: "name is too long", details: null }));
  expect(await screen.findByRole("alert")).toHaveTextContent("name is too long");
  expect(screen.getByLabelText("Name")).toHaveValue("uptime-2");
  expect(useToasts.getState().list).toEqual([]);
});
