import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { EditEvent, RemoteEntryDto } from "../../bindings";

const commands = vi.hoisted(() => ({
  sftpOpen: vi.fn(),
  sftpClose: vi.fn(),
  sftpList: vi.fn(),
  sftpEdit: vi.fn(),
  sftpEditStop: vi.fn(),
}));
const chans = vi.hoisted(() => ({ list: [] as { onmessage: (m: unknown) => void }[] }));
vi.mock("../../bindings", () => ({ commands }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
    constructor() {
      chans.list.push(this);
    }
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));
import { useSessions } from "../../state/sessions";
import { useSidePane } from "../sidepane/useSidePane";
import type { SideViewCtx } from "../sidepane/views";
import { FilesView } from "./FilesView";
import { useEdits } from "./useEdits";
import { useFiles } from "./useSftp";

const HOME = "/srv/app";
const ent = (name: string, kind: RemoteEntryDto["kind"]): RemoteEntryDto => ({
  name,
  path: `${HOME}/${name}`,
  kind,
  size: 10,
  mtime: 1_700_000_000,
  mode: 0o644,
});
const ctx: SideViewCtx = { tabId: "t1", hostId: "h1", backendId: "b1", route: { Session: "b1" } };

beforeEach(() => {
  Object.values(commands).forEach((f) => f.mockReset());
  chans.list = [];
  commands.sftpOpen.mockResolvedValue({ id: "s1", home: HOME, warning: null });
  commands.sftpClose.mockResolvedValue(null);
  commands.sftpList.mockResolvedValue([ent("app.conf", { type: "File" }), ent("logs", { type: "Dir" })]);
  commands.sftpEdit.mockResolvedValue("e1");
  commands.sftpEditStop.mockResolvedValue(null);
  useFiles.setState({ tabs: {}, rows: {}, closing: null });
  useEdits.setState({ rows: {} });
  useSidePane.setState({ tabs: {} });
  useSessions.setState({ sessions: {} });
});

const edit = async (name: string) => {
  await userEvent.click(await screen.findByRole("button", { name: `Actions for ${name}` }));
  return screen.findByRole("menuitem", { name: "Edit" });
};
const send = (e: EditEvent) => act(() => chans.list[0]?.onmessage(e));

it("Edit opens the file, shows when each change is saved or fails, and Stop ends it", async () => {
  render(<FilesView {...ctx} maximized={false} />);
  await userEvent.click(await edit("app.conf"));
  expect(commands.sftpEdit).toHaveBeenCalledWith("s1", `${HOME}/app.conf`, chans.list[0]);
  const row = await screen.findByText("Editing app.conf");
  send({ type: "Uploaded", data: { at: 1_700_000_000 } });
  await waitFor(() => expect(row.parentElement).toHaveTextContent(/saved \d\d:\d\d/));
  send({ type: "UploadFailed", data: "no space left" });
  await waitFor(() => expect(row.parentElement).toHaveTextContent("no space left"));
  await userEvent.click(screen.getByRole("button", { name: "Stop editing app.conf" }));
  expect(commands.sftpEditStop).toHaveBeenCalledWith("e1");
  await waitFor(() => expect(screen.queryByText("Editing app.conf")).toBeNull());
});

it("Edit is only for files", async () => {
  render(<FilesView {...ctx} maximized={false} />);
  expect(await edit("logs")).toHaveAttribute("aria-disabled", "true");
});

it("a refused edit says why and leaves no row", async () => {
  commands.sftpEdit.mockRejectedValue({
    kind: "InvalidInput",
    message: "files over 50 MiB are not edited",
    details: null,
  });
  render(<FilesView {...ctx} maximized={false} />);
  await userEvent.click(await edit("app.conf"));
  expect(await screen.findByText(/over 50 MiB/)).toBeInTheDocument();
  expect(screen.queryByText("Editing app.conf")).toBeNull();
});

it("closing the view stops its edits", async () => {
  const r = render(<FilesView {...ctx} maximized={false} />);
  await userEvent.click(await edit("app.conf"));
  await screen.findByText("Editing app.conf");
  r.unmount();
  expect(commands.sftpEditStop).toHaveBeenCalledWith("e1");
  expect(Object.keys(useEdits.getState().rows)).toHaveLength(0);
});
