import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { HostSummary, TransferEvent } from "../../bindings";

const commands = vi.hoisted(() => ({
  appStatus: vi.fn(),
  localInfo: vi.fn(),
  sftpOpen: vi.fn(),
  sftpClose: vi.fn(),
  sftpList: vi.fn(),
  transferCancel: vi.fn(),
  transferResolve: vi.fn(),
  transferPause: vi.fn(),
  transferResume: vi.fn(),
  sftpEditStop: vi.fn(),
}));
vi.mock("../../bindings", () => ({ commands }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
  },
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));
vi.mock("../hosts/HostsTab", () => ({ HostsTab: () => null }));
vi.mock("../hosts/Keychain", () => ({ Keychain: () => null }));
vi.mock("../prompts/PromptHost", () => ({ PromptHost: () => null }));
vi.mock("../tunnels/TunnelHost", () => ({ TunnelHost: () => null }));
// The terminal itself is out of scope: each tab panel (PaneTree) still renders its side pane and rail.
vi.mock("../terminal/TerminalView", () => ({ TerminalView: () => null }));
import { Shell } from "../../app/App";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { addView, sideCtxFor, useSidePane } from "../sidepane/useSidePane";
import { useEdits } from "./useEdits";
import { applyTransfer, useFiles } from "./useSftp";

const HOST = {
  id: "h1",
  label: "prod-db",
  folder: [],
  hostname: "10.0.4.12",
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  username: "deploy",
  identity: null,
  auth: null,
  terminal: null,
} as const satisfies HostSummary;
const conflict: TransferEvent["state"] = {
  type: "Conflict",
  data: { name: "current", existing_size: 10, existing_mtime: null },
};
let prod = "",
  other = "";

beforeEach(() => {
  Object.values(commands).forEach((f) => f.mockReset().mockResolvedValue(null));
  commands.sftpOpen.mockResolvedValue({ id: "s1", home: "/srv/app/releases", warning: null });
  commands.sftpList.mockResolvedValue([]);
  useHosts.setState({ hosts: [HOST] });
  useSessions.setState({ sessions: {} });
  useSidePane.setState({ tabs: {} });
  useFiles.setState({ tabs: {}, rows: {}, closing: null });
  useEdits.setState({ rows: {} });
  const s = useSessions.getState();
  other = s.open({ quick: "ops@edge" }, "ops@edge");
  prod = s.open({ hostId: "h1" }, "prod-db");
  s.markUp(other, "b-other");
  s.markUp(prod, "b-prod");
  useUi.setState({ active: prod });
});

const event = (tab: string, id: string, state: TransferEvent["state"]) =>
  act(() =>
    applyTransfer(tab, "batch", { id, label: "current", dir: "Up", state }, "/srv/app/releases", "deploy@prod-db"),
  );

it("a background tab's conflict never asks over the active tab; its tab shows the dot", async () => {
  event(other, "x1", conflict);
  // Its Files view is mounted (hidden with its tab), so only the active-tab rule keeps the dialog away.
  act(() => addView(sideCtxFor(other, useSessions.getState().sessions[other]), "core.files"));
  render(<Shell />);
  await waitFor(() => expect(commands.sftpOpen).toHaveBeenCalledWith({ Session: "b-other" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.getByRole("tab", { name: /ops@edge/ })).toHaveAttribute("aria-description", "Waiting for your answer");
  expect(screen.getByRole("tab", { name: /prod-db/ })).not.toHaveAttribute("aria-description");
  // The pill is for the active tab only.
  expect(screen.queryByRole("button", { name: /needs? an answer/ })).toBeNull();
});

it("the active tab's conflict with the pane closed shows the pill; clicking it opens Files and the dialog", async () => {
  event(prod, "x1", conflict);
  event(prod, "x2", conflict);
  render(<Shell />);
  expect(screen.queryByRole("dialog")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "2 transfers need an answer" }));
  expect(useSidePane.getState().tabs[prod]?.open).toBe(true);
  const dlg = await screen.findByRole("dialog");
  expect(within(dlg).getByRole("heading")).toHaveTextContent(
    "deploy@prod-db: /srv/app/releases/current already exists",
  );
  expect(screen.queryByRole("button", { name: /need an answer/ })).toBeNull();
});

it("the pill is hidden while Files cannot serve the focused pane (P52)", () => {
  event(prod, "x1", conflict);
  useSessions.setState((s) => ({ sessions: { ...s.sessions, [prod]: { ...s.sessions[prod]!, state: "connecting" } } }));
  render(<Shell />);
  expect(screen.queryByRole("button", { name: /needs? an answer/ })).toBeNull();
});

it("closing a tab with live transfers asks, then cancels them and closes", async () => {
  event(prod, "x1", { type: "Running", data: { done: 1, total: 2 } });
  event(prod, "x2", { type: "Failed", data: "lost" });
  render(<Shell />);
  act(() => useUi.getState().closeTab(prod));
  const dlg = await screen.findByRole("dialog");
  expect(within(dlg).getByRole("heading")).toHaveTextContent(/^Close prod-db and stop 2 transfers\?$/);
  // P76: what stopping does to partial files, as the backend does it (cancel deletes a single file's .part).
  expect(dlg).toHaveTextContent(
    "Partial files are deleted. A folder keeps the files already copied and the .part of the one in progress.",
  );
  expect(useSessions.getState().sessions[prod]).toBeDefined();
  await userEvent.click(within(dlg).getByRole("button", { name: "Close and stop" }));
  await waitFor(() => expect(useSessions.getState().sessions[prod]).toBeUndefined());
  expect(commands.transferCancel).toHaveBeenCalledWith("x1");
  expect(commands.transferCancel).toHaveBeenCalledWith("x2");
  expect(useFiles.getState().rows).toEqual({});
  // A late event for the closed tab does not bring its row back.
  event(prod, "x1", { type: "Running", data: { done: 2, total: 2 } });
  expect(useFiles.getState().rows).toEqual({});
});

it("closing a tab without live transfers closes at once", () => {
  event(other, "x9", { type: "Done", data: { skipped: ["a: special file"] } });
  render(<Shell />);
  act(() => useUi.getState().closeTab(other));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(useSessions.getState().sessions[other]).toBeUndefined();
  expect(commands.transferCancel).not.toHaveBeenCalled();
});

const editing = (tab: string, name = "app.conf", editId = "e1") =>
  useEdits.setState({ rows: { [editId]: { tabId: tab, name, editId, note: "editing", stopping: false } } });
const closeTab = async () => {
  render(<Shell />);
  act(() => useUi.getState().closeTab(prod));
  return screen.findByRole("dialog");
};

it("closing a tab with running edits says so, saves them, and closes", async () => {
  editing(prod);
  const dlg = await closeTab();
  expect(within(dlg).getByRole("heading")).toHaveTextContent(/^Close prod-db and stop 1 edit\?$/);
  expect(dlg).not.toHaveTextContent("Partial files");
  await userEvent.click(within(dlg).getByRole("button", { name: "Close and stop" }));
  await waitFor(() => expect(useSessions.getState().sessions[prod]).toBeUndefined());
  expect(commands.sftpEditStop).toHaveBeenCalledWith("e1", false);
  expect(useEdits.getState().rows).toEqual({});
});

it("transfers and edits are counted together", async () => {
  event(prod, "x1", { type: "Running", data: { done: 1, total: 2 } });
  editing(prod);
  const dlg = await closeTab();
  expect(within(dlg).getByRole("heading")).toHaveTextContent(/^Close prod-db and stop 1 transfer and 1 edit\?$/);
});

it("unsaved edit changes are asked about; Keep editing leaves the tab open, Discard closes it", async () => {
  editing(prod);
  commands.sftpEditStop.mockImplementation((_id: string, discard: boolean) =>
    discard ? Promise.resolve(null) : Promise.reject({ kind: "Unsaved", message: "not saved", details: null }),
  );
  const dlg = await closeTab();
  await userEvent.click(within(dlg).getByRole("button", { name: "Close and stop" }));
  const ask = await screen.findByRole("heading", { name: "Discard your unsaved changes to app.conf?" });
  expect(useSessions.getState().sessions[prod]).toBeDefined();
  await userEvent.click(
    within(ask.closest("[role=dialog]") as HTMLElement).getByRole("button", { name: "Keep editing" }),
  );
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(useSessions.getState().sessions[prod]).toBeDefined();
  expect(useEdits.getState().rows).not.toEqual({});
  act(() => useUi.getState().closeTab(prod));
  await userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Close and stop" }));
  await userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Discard" }));
  await waitFor(() => expect(useSessions.getState().sessions[prod]).toBeUndefined());
  expect(commands.sftpEditStop).toHaveBeenLastCalledWith("e1", true);
});

it("while a tab's discard question is open, closing another tab waits and acts on nothing", async () => {
  editing(prod);
  commands.sftpEditStop.mockImplementation((_id: string, discard: boolean) =>
    discard ? Promise.resolve(null) : Promise.reject({ kind: "Unsaved", message: "not saved", details: null }),
  );
  const dlg = await closeTab();
  await userEvent.click(within(dlg).getByRole("button", { name: "Close and stop" }));
  await screen.findByRole("heading", { name: "Discard your unsaved changes to app.conf?" });
  act(() => useUi.getState().closeTab(other));
  expect(useSessions.getState().sessions[other]).toBeDefined();
  expect(useSessions.getState().sessions[prod]).toBeDefined();
  expect(screen.getByRole("heading", { name: "Discard your unsaved changes to app.conf?" })).toBeInTheDocument();
  await userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Discard" }));
  await waitFor(() => expect(useSessions.getState().sessions[prod]).toBeUndefined());
  expect(useSessions.getState().sessions[other]).toBeDefined();
});
