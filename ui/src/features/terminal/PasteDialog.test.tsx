import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { HostSummary } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { setSetting, useSettings } from "../../state/tabs";
import { registerPaster } from "../panes/panes";
import { PasteDialog } from "./PasteDialog";
import { requestPaste, usePasteAsk } from "./pasteGuard";

const host = (id: string, label: string, tags: string[]): HostSummary => ({
  id,
  label,
  folder: [],
  hostname: "10.0.0.1",
  port: 22,
  tags,
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  unverified_change: null,
  unverified_waiting: 0,
  holds_secrets: false,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
});
const pasted: string[] = [];
const open = (hostId: string, label: string) => {
  const id = useSessions.getState().open({ hostId }, label);
  registerPaster(id, (t) => pasted.push(t));
  useSessions.getState().markUp(id, `back-${id}`);
  return id;
};

beforeEach(() => {
  pasted.length = 0;
  useSessions.setState({ sessions: {} });
  usePasteAsk.setState({ ask: null });
  useHosts.setState({ hosts: [host("h1", "db", []), host("hp", "prod-db", ["prod"])] });
  setSetting({ pasteAsk: true, pasteSkip: [] });
});

it("asks with the line count, a preview, and Don't ask again for this host", async () => {
  const id = open("h1", "db");
  render(<PasteDialog />);
  act(() => requestPaste(id, "a\nb\nc\nd\ne\nf\ng\n"));
  const dlg = screen.getByRole("dialog", { name: "Paste 7 lines into db?" });
  expect(dlg.querySelector("pre")?.textContent).toBe("a\nb\nc\nd\ne\n… 2 more ⏎");
  expect(screen.queryByText("This host is tagged PROD.")).toBeNull();
  await userEvent.click(screen.getByRole("checkbox", { name: "Don't ask again for this host" }));
  await userEvent.click(screen.getByRole("button", { name: "Paste 7 lines" }));
  expect(pasted).toEqual(["a\nb\nc\nd\ne\nf\ng\n"]);
  expect(useSettings.getState().pasteSkip).toEqual(["h1"]);
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("Cancel pastes nothing and remembers nothing", async () => {
  const id = open("h1", "db");
  render(<PasteDialog />);
  act(() => requestPaste(id, "ls\n"));
  expect(screen.getByRole("dialog", { name: "Paste 1 line into db?" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("checkbox", { name: "Don't ask again for this host" }));
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(pasted).toEqual([]);
  expect(useSettings.getState().pasteSkip).toEqual([]);
});

it("a PROD host shows its badge and says so, with no opt-out", () => {
  const id = open("hp", "prod-db");
  render(<PasteDialog />);
  act(() => requestPaste(id, "a\nb"));
  expect(screen.getByRole("dialog", { name: "Paste 2 lines into prod-db?" })).toBeInTheDocument();
  expect(screen.getByText("PROD")).toBeInTheDocument();
  expect(screen.getByText("This host is tagged PROD.")).toBeInTheDocument();
  expect(screen.queryByRole("checkbox")).toBeNull();
});

it("focus goes back to the source pane's terminal, whoever had it when the ask opened (the palette, gone by then)", async () => {
  const id = open("h1", "db");
  const pane = document.createElement("div");
  pane.dataset.pane = id;
  pane.innerHTML = '<textarea class="xterm-helper-textarea"></textarea>';
  const palette = document.createElement("input");
  document.body.append(pane, palette);
  palette.focus();
  render(<PasteDialog />);
  act(() => requestPaste(id, "a\nb"));
  palette.remove();
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await vi.waitFor(() => expect(pane.querySelector("textarea")).toHaveFocus());
  pane.remove();
});
