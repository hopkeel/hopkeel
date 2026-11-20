import { act, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { RemoteEntryDto } from "../../bindings";

const h = vi.hoisted(() => ({
  drop: null as null | ((e: { payload: unknown }) => void),
  osDrop: true,
  open: vi.fn(),
}));
const commands = vi.hoisted(() => ({
  sftpOpen: vi.fn(),
  sftpClose: vi.fn(),
  sftpList: vi.fn(),
  sftpUpload: vi.fn(),
  sftpDownload: vi.fn(),
  sftpMkdir: vi.fn(),
  sftpRename: vi.fn(),
  sftpRemove: vi.fn(),
  sftpChmod: vi.fn(),
  transferPause: vi.fn(),
  transferResume: vi.fn(),
  transferCancel: vi.fn(),
  transferResolve: vi.fn(),
}));
vi.mock("../../bindings", () => ({ commands }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: h.open }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: async (f: (e: { payload: unknown }) => void) => {
      h.drop = f;
      return () => void (h.drop = null);
    },
  }),
}));
vi.mock("../../app/platform", async (orig) => ({
  ...(await orig<object>()),
  get OS_FILE_DROP() {
    return h.osDrop;
  },
}));
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { SidePane } from "../sidepane/SidePane";
import { addView, togglePane, useSidePane } from "../sidepane/useSidePane";
import type { SideViewCtx } from "../sidepane/views";
import { FilesView } from "./FilesView";
import { browseFiles } from "./register";
import { CLOSED, useFileOps } from "./FileDialogs";
import { useFiles } from "./useSftp";

const HOME = "/srv/app/releases";
const elementFromPoint = document.elementFromPoint;
afterEach(() => void (document.elementFromPoint = elementFromPoint));
const e = (name: string, kind: RemoteEntryDto["kind"], size = 0): RemoteEntryDto => ({
  name,
  path: `${HOME}/${name}`,
  kind,
  size,
  mtime: 1_700_000_000,
  mode: kind.type === "Dir" ? 0o755 : 0o644,
});
const ENTRIES = [
  e("deploy.log", { type: "File" }, 84_000),
  e("2026-11-18", { type: "Dir" }),
  e(".env.production", { type: "File" }, 1200),
  e("current", { type: "Symlink", data: { target: "2026-11-18", to_dir: true } }),
  e("2026-11-12", { type: "Dir" }),
];
const ctx: SideViewCtx = { tabId: "t1", hostId: "h1", backendId: "b1", route: { Session: "b1" } };

beforeEach(() => {
  Object.values(commands).forEach((f) => f.mockReset());
  commands.sftpOpen.mockResolvedValue({ id: "s1", home: HOME, warning: null });
  commands.sftpClose.mockResolvedValue(null);
  commands.sftpList.mockResolvedValue(ENTRIES);
  commands.sftpUpload.mockResolvedValue(["x1"]);
  commands.sftpRemove.mockResolvedValue(null);
  useFiles.setState({ tabs: {}, rows: {}, closing: null });
  useSidePane.setState({ tabs: {} });
  useSessions.setState({ sessions: {} });
  h.osDrop = true;
  h.open.mockReset();
  h.drop = null;
});

const names = () =>
  within(screen.getByRole("grid", { name: "Files" }))
    .getAllByRole("row")
    .map((r) => r.getAttribute("aria-label"))
    .filter(Boolean);
const view = async () => {
  const r = render(<FilesView {...ctx} maximized={false} />);
  await screen.findByRole("row", { name: "deploy.log" });
  return r;
};

it("lists dirs first and hides dotfiles until Show hidden", async () => {
  await view();
  expect(names()).toEqual(["2026-11-12", "2026-11-18", "current", "deploy.log"]);
  expect(screen.getByRole("row", { name: "current" })).toHaveTextContent("→ 2026-11-18");
  await userEvent.click(screen.getByRole("button", { name: "Show hidden files" }));
  expect(names()).toEqual(["2026-11-12", "2026-11-18", ".env.production", "current", "deploy.log"]);
  expect(screen.getByRole("button", { name: "Show hidden files" })).toHaveAttribute("aria-pressed", "true");
});

it("toolbar per A-08 / P65: Upload is icon + text, New folder and Show hidden are icon-only", async () => {
  await view();
  const up = screen.getByRole("button", { name: "Upload" });
  expect(up).toHaveTextContent("Upload");
  expect(up.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
  const mk = screen.getByRole("button", { name: "New folder" });
  expect(mk).toHaveTextContent("");
  expect(mk).toHaveAttribute("title", "New folder");
  const hid = screen.getByRole("button", { name: "Show hidden files" });
  expect(hid).toHaveTextContent("");
  expect(hid).toHaveAttribute("aria-pressed", "false");
});

it("Backspace goes to parent", async () => {
  await view();
  fireEvent.keyDown(screen.getByRole("row", { name: "deploy.log" }), { key: "Backspace" });
  await waitFor(() => expect(commands.sftpList).toHaveBeenLastCalledWith("s1", "/srv/app"));
});

it("Enter on dir navigates, and the region subtitle follows the path", async () => {
  act(() => togglePane(ctx));
  act(() => addView(ctx, "core.files"));
  render(<SidePane ctx={ctx} tabTitle="prod-db" />);
  await screen.findByRole("row", { name: "deploy.log" });
  expect(document.querySelector(".sp-rsub")).toHaveTextContent(HOME);
  fireEvent.keyDown(screen.getByRole("row", { name: "2026-11-18" }), { key: "Enter" });
  await waitFor(() => expect(commands.sftpList).toHaveBeenLastCalledWith("s1", `${HOME}/2026-11-18`));
  expect(document.querySelector(".sp-rsub")).toHaveTextContent(`${HOME}/2026-11-18`);
  expect(screen.getByRole("button", { name: "2026-11-18" })).toBeInTheDocument(); // breadcrumb segment
});

it("delete confirm names the item, and Ctrl+A counts them all", async () => {
  await view();
  const row = screen.getByRole("row", { name: "deploy.log" });
  fireEvent.keyDown(row, { key: "Delete" });
  const dlg = await screen.findByRole("dialog");
  expect(dlg).toHaveTextContent("Delete deploy.log?");
  await userEvent.click(within(dlg).getByRole("button", { name: "Delete" }));
  expect(commands.sftpRemove).toHaveBeenCalledWith("s1", `${HOME}/deploy.log`, false);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  fireEvent.keyDown(screen.getByRole("row", { name: "deploy.log" }), { key: "a", ctrlKey: true });
  fireEvent.keyDown(screen.getByRole("row", { name: "deploy.log" }), { key: "Delete" });
  expect(await screen.findByRole("dialog")).toHaveTextContent("Delete 4 items?");
});

it("keys typed in the filter box do not act on the list", async () => {
  await view();
  const filter = screen.getByRole("searchbox", { name: "Filter" });
  fireEvent.keyDown(filter, { key: "Backspace" });
  fireEvent.keyDown(filter, { key: "Delete" });
  expect(commands.sftpList).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("drop of OS files calls sftpUpload with current dir", async () => {
  await view();
  const zone = screen.getByRole("grid", { name: "Files" });
  document.elementFromPoint = () => zone;
  await waitFor(() => expect(h.drop).not.toBeNull());
  act(() => h.drop?.({ payload: { type: "drop", paths: ["/home/me/a.txt"], position: { x: 10, y: 10 } } }));
  expect(commands.sftpUpload).toHaveBeenCalledWith("s1", ["/home/me/a.txt"], HOME, expect.anything());
  // A drop outside the view is not an upload.
  document.elementFromPoint = () => document.body;
  act(() => h.drop?.({ payload: { type: "drop", paths: ["/home/me/b.txt"], position: { x: 900, y: 10 } } }));
  expect(commands.sftpUpload).toHaveBeenCalledTimes(1);
});

it("where OS drop is unavailable, dragging files over the view shows the hint", async () => {
  h.osDrop = false;
  await view();
  expect(h.drop).toBeNull();
  fireEvent.dragOver(screen.getByRole("grid", { name: "Files" }), { dataTransfer: { types: ["Files"] } });
  expect(screen.getByText("Drop isn't available on this platform yet — use Upload")).toBeInTheDocument();
});

it("closes the SFTP session on unmount and reopens on a new route", async () => {
  const r = await view();
  r.rerender(<FilesView {...ctx} backendId="b2" route={{ Session: "b2" }} maximized={false} />);
  await waitFor(() => expect(commands.sftpOpen).toHaveBeenLastCalledWith({ Session: "b2" }));
  expect(commands.sftpClose).toHaveBeenCalledWith("s1");
  r.unmount();
  expect(commands.sftpClose).toHaveBeenCalledTimes(2);
});

it("Browse files opens host tab with Files maximized, and focuses it the next time", () => {
  act(() => browseFiles("h1", "prod-db"));
  const ids = Object.keys(useSessions.getState().sessions);
  expect(ids).toHaveLength(1);
  const id = ids[0] ?? "";
  expect(useUi.getState().active).toBe(id);
  const pane = useSidePane.getState().tabs[id];
  expect(pane?.open).toBe(true);
  expect(pane?.max).toBe("core.files");
  expect(pane?.regions.map((r) => r.viewId)).toContain("core.files");
  act(() => useUi.setState({ active: "hosts" }));
  act(() => browseFiles("h1", "prod-db"));
  expect(Object.keys(useSessions.getState().sessions)).toEqual([id]);
  expect(useUi.getState().active).toBe(id);
});

it("keys keep working after navigating, also from an empty folder", async () => {
  await view();
  screen.getByRole("row", { name: "2026-11-12" }).focus();
  commands.sftpList.mockResolvedValueOnce([]);
  await userEvent.keyboard("{Enter}");
  await screen.findByText("Nothing here.");
  expect(document.activeElement).toBe(screen.getByRole("grid", { name: "Files" }));
  await userEvent.keyboard("{Backspace}");
  await waitFor(() => expect(commands.sftpList).toHaveBeenLastCalledWith("s1", HOME));
  await screen.findByRole("row", { name: "deploy.log" });
  expect(document.activeElement).toBe(screen.getByRole("row", { name: "2026-11-12" }));
  await userEvent.keyboard("{Backspace}");
  await waitFor(() => expect(commands.sftpList).toHaveBeenLastCalledWith("s1", "/srv/app"));
});

it("Upload sends the picked files to the current folder; Enter on a file downloads it to a picked folder", async () => {
  await view();
  h.open.mockResolvedValueOnce(["/home/me/a.txt", "/home/me/b.txt"]);
  await userEvent.click(screen.getByRole("button", { name: "Upload" }));
  await waitFor(() =>
    expect(commands.sftpUpload).toHaveBeenCalledWith(
      "s1",
      ["/home/me/a.txt", "/home/me/b.txt"],
      HOME,
      expect.anything(),
    ),
  );
  h.open.mockResolvedValueOnce("/home/me/Downloads");
  commands.sftpDownload.mockResolvedValue(["d1"]);
  fireEvent.keyDown(screen.getByRole("row", { name: "deploy.log" }), { key: "Enter" });
  await waitFor(() =>
    expect(commands.sftpDownload).toHaveBeenCalledWith(
      "s1",
      [`${HOME}/deploy.log`],
      "/home/me/Downloads",
      expect.anything(),
    ),
  );
  expect(h.open).toHaveBeenLastCalledWith(expect.objectContaining({ directory: true }));
});

it("Home and End move to the first and last row; Enter on a special file does nothing", async () => {
  commands.sftpList.mockResolvedValue([...ENTRIES, e("sock", { type: "Other" })]);
  await view();
  screen.getByRole("row", { name: "deploy.log" }).focus();
  await userEvent.keyboard("{Home}");
  expect(screen.getByRole("row", { name: "2026-11-12" })).toHaveFocus();
  await userEvent.keyboard("{End}");
  expect(screen.getByRole("row", { name: "sock" })).toHaveFocus();
  h.open.mockClear();
  await userEvent.keyboard("{Enter}");
  expect(h.open).not.toHaveBeenCalled();
  expect(commands.sftpList).toHaveBeenCalledTimes(1);
});

it("a tab that moves to another host starts at that host's home", async () => {
  useFiles.setState({ tabs: { t1: { path: "/var/log", host: "h0", filter: "", hidden: false, rev: 0, note: null } } });
  await view();
  expect(commands.sftpList).toHaveBeenLastCalledWith("s1", HOME);
  // The same host keeps where it was.
  useFiles.setState({ tabs: { t1: { path: "/var/log", host: "h1", filter: "", hidden: false, rev: 0, note: null } } });
  commands.sftpList.mockClear();
  render(<FilesView {...ctx} tabId="t1" maximized={false} />);
  await waitFor(() => expect(commands.sftpList).toHaveBeenCalledWith("s1", "/var/log"));
});

it("a change with the session gone says so instead of closing as done", async () => {
  const { result } = renderHook(() => useFileOps("t1", null, HOME, "deploy@prod-db"));
  expect(await result.current.mkdir("x")).toBe(CLOSED);
  expect(await result.current.chmod(ENTRIES[0] as RemoteEntryDto, 0o600)).toBe(CLOSED);
  expect(commands.sftpMkdir).not.toHaveBeenCalled();
});

it("shows why SFTP is unavailable as help text, with server text made visible", async () => {
  commands.sftpOpen.mockRejectedValue({
    kind: "SftpUnavailable",
    message: 'Your shell prints text when it starts ("hi\u001b[31m there‮"), which breaks SFTP.',
    details: null,
  });
  render(<FilesView {...ctx} maximized={false} />);
  const note = await screen.findByRole("alert");
  expect(note).toHaveTextContent('Your shell prints text when it starts ("hi there\\u202e"), which breaks SFTP.');
  expect(note).toHaveClass("fv-help");
  expect(note.textContent).not.toMatch(/ssh error/);
});

it("help text shows a `config line` as code, not with literal backticks", async () => {
  commands.sftpOpen.mockRejectedValue({
    kind: "SftpUnavailable",
    message: "Ask its admin to add `Subsystem sftp internal-sftp` to sshd_config.",
    details: null,
  });
  render(<FilesView {...ctx} maximized={false} />);
  const note = await screen.findByRole("alert");
  expect(note).toHaveTextContent("Ask its admin to add Subsystem sftp internal-sftp to sshd_config.");
  expect(note.querySelector("code")).toHaveTextContent("Subsystem sftp internal-sftp");
});

// A-09: a row's right-click and Shift+F10 open its ⋯ menu's items; the blank area offers the toolbar's.
const menuNames = (m: HTMLElement) =>
  within(m)
    .getAllByRole("menuitem")
    .map((i) => i.textContent);
it("a file row's context menu has its ⋯ menu's items, selects the row first, and opens from Shift+F10", async () => {
  await view();
  const row = screen.getByRole("row", { name: "deploy.log" });
  await userEvent.click(within(row).getByRole("button", { name: "Actions for deploy.log" }));
  const dots = menuNames(await screen.findByRole("menu"));
  expect(dots).toEqual(["Download", "Edit", "Rename…F2", "Copy path", "Permissions…", "Delete…Del"]);
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  fireEvent.contextMenu(row);
  expect(menuNames(await screen.findByRole("menu"))).toEqual(dots);
  expect(row).toHaveAttribute("aria-selected", "true");
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  // A folder row: Edit is left out.
  fireEvent.contextMenu(screen.getByRole("row", { name: "2026-11-18" }));
  expect(menuNames(await screen.findByRole("menu"))).toEqual([
    "Download",
    "Rename…F2",
    "Copy path",
    "Permissions…",
    "Delete…Del",
  ]);
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  row.focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  expect(menuNames(await screen.findByRole("menu"))).toEqual(dots);
});

it("inside a multi-selection, the menu acts on all of it and says so; single-item actions are left out", async () => {
  await view();
  const row = screen.getByRole("row", { name: "deploy.log" });
  fireEvent.keyDown(row, { key: "a", ctrlKey: true });
  fireEvent.contextMenu(row);
  expect(menuNames(await screen.findByRole("menu"))).toEqual(["Download 4 items", "Delete 4 items…Del"]);
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  // The ⋯ of a row in the selection says the same.
  await userEvent.click(within(row).getByRole("button", { name: "Actions for deploy.log" }));
  expect(menuNames(await screen.findByRole("menu"))).toEqual(["Download 4 items", "Delete 4 items…Del"]);
  await userEvent.click(await screen.findByRole("menuitem", { name: /^Delete 4 items…/ }));
  expect(await screen.findByRole("dialog")).toHaveTextContent("Delete 4 items?");
});

it("the blank area's context menu offers Upload…, New folder… and Show hidden files; never on a row", async () => {
  await view();
  const body = document.querySelector<HTMLElement>(".fv-body");
  if (!body) throw new Error("no list body");
  fireEvent.contextMenu(body);
  const menu = await screen.findByRole("menu", { name: "Folder actions" });
  expect(menuNames(menu)).toEqual(["Upload…", "New folder…", "Show hidden files"]);
  await userEvent.click(within(menu).getByRole("menuitem", { name: "New folder…" }));
  expect(await screen.findByRole("dialog")).toBeInTheDocument();
});
