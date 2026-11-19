import { act, render, renderHook, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const { fixed } = vi.hoisted(() => {
  const empty = {
    identity: null,
    no_identity: false,
    proxy: null,
    no_proxy: false,
    jump: null,
    env: null,
    startup_snippet: null,
    terminal: null,
    detect_os: null,
    agent_forward: null,
  };
  const host = {
    ...empty,
    id: "h1",
    label: "db-1",
    hostname: "10.0.0.1",
    port: null,
    username: null,
    folder: ["prod"],
    env: {},
    tags: [],
  };
  const fns: Record<string, unknown> = {
    getHost: vi.fn(async () => host),
    getFolderSettings: vi.fn(async () => empty),
    saveHost: vi.fn(async () => "h1"),
    saveFolderSettings: vi.fn(async () => null),
    getIdentity: vi.fn(async () => ({
      id: "i1",
      label: "ops",
      username: "root",
      auth_type: "password",
      key_id: null,
      has_password: true,
    })),
    saveIdentity: vi.fn(async () => "i1"),
    totpCode: vi.fn(async () => null),
    vaultInfo: vi.fn(async () => ({ id: "v", name: "personal" })),
  };
  return { fixed: fns };
});
vi.mock("../../bindings", () => ({
  // Anything not listed (lists, tunnels) resolves to an empty list.
  commands: new Proxy({}, { get: (_, k: string) => fixed[k] ?? (async () => []) }),
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { editorFolderMoved, requestEditor, showEditor, toggleRail, useRailShown, useUi } from "../../state/ui";
import { EditorFlyover } from "./EditorFlyover";

beforeEach(() => {
  act(() => showEditor(null));
  useHosts.setState({ identities: [], hosts: [], keys: [], loaded: false, vault: { id: "v", name: "personal" } });
});

const editHost = () => act(() => requestEditor({ kind: "host", id: "h1", folder: [] }));

it("the host editor opens in the flyover and saves as before, then closes", async () => {
  render(<EditorFlyover />);
  editHost();
  const name = await screen.findByLabelText("Name");
  expect(screen.getByRole("dialog", { name: "Edit db-1" })).toHaveAttribute("aria-modal", "false");
  await userEvent.type(name, "x");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(commands.saveHost).toHaveBeenCalledWith(expect.objectContaining({ label: "db-1x" })));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(screen.queryByText(/Discard/)).toBeNull();
});

it("Cancel with unsaved changes asks; Keep editing stays, Discard closes", async () => {
  render(<EditorFlyover />);
  editHost();
  await userEvent.type(await screen.findByLabelText("Name"), "x");
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(await screen.findByText("Discard your changes to db-1x?")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Keep editing" }));
  expect(screen.getByLabelText("Name")).toHaveValue("db-1x");
  await userEvent.click(screen.getByRole("button", { name: "Close editor" }));
  await userEvent.click(await screen.findByRole("button", { name: "Discard" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Edit db-1x" })).toBeNull());
  expect(useUi.getState().editor).toBeNull();
});

it("a clean editor closes without asking", async () => {
  render(<EditorFlyover />);
  editHost();
  await screen.findByLabelText("Name");
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("opening a second editor with unsaved changes asks first", async () => {
  render(<EditorFlyover />);
  editHost();
  await userEvent.type(await screen.findByLabelText("Name"), "x");
  act(() => requestEditor({ kind: "folder", folder: ["prod"] }));
  expect(await screen.findByText("Discard your changes to db-1x?")).toBeInTheDocument();
  expect(screen.getByLabelText("Name")).toHaveValue("db-1x");
  await userEvent.click(screen.getByRole("button", { name: "Discard" }));
  expect(await screen.findByRole("dialog", { name: "Folder: prod" })).toBeInTheDocument();
});

it("the folder editor saves in the flyover", async () => {
  render(<EditorFlyover />);
  act(() => requestEditor({ kind: "folder", folder: ["prod"] }));
  await userEvent.click(await screen.findByRole("checkbox", { name: "Forward my SSH agent" }));
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(useUi.getState().editor).toBeNull());
  expect(vi.mocked(commands.saveFolderSettings).mock.lastCall?.[1]).toMatchObject({ agent_forward: true });
});

it("the identity editor: a pasted key is dirty, and a fresh new identity starts empty", async () => {
  render(<EditorFlyover />);
  act(() => requestEditor({ kind: "identity", id: null }));
  expect(screen.getByRole("dialog", { name: "New identity" })).toBeInTheDocument();
  await userEvent.click(screen.getByLabelText("Import file or paste"));
  await userEvent.type(screen.getByLabelText("Paste a private key"), "-----BEGIN KEY");
  act(() => requestEditor({ kind: "identity", id: "i1" }));
  await userEvent.click(await screen.findByRole("button", { name: "Discard" }));
  expect(await screen.findByDisplayValue("root")).toBeInTheDocument();
  act(() => requestEditor({ kind: "identity", id: null }));
  await userEvent.click(screen.getByLabelText("Import file or paste"));
  expect(screen.getByLabelText("Paste a private key")).toHaveValue("");
});

it("the rail is hidden while the flyover is open and comes back as it was", () => {
  useUi.setState({ railOpen: true });
  const { result } = renderHook(() => useRailShown());
  expect(result.current).toBe(true);
  act(() => requestEditor({ kind: "identity", id: null }));
  expect(result.current).toBe(false);
  act(() => requestEditor(null));
  expect(result.current).toBe(true);
  expect(useUi.getState().railOpen).toBe(true);
});

it("a clean editor whose host is deleted closes", async () => {
  useHosts.setState({ hosts: [{ id: "h1" } as never], loaded: true });
  render(<EditorFlyover />);
  editHost();
  await screen.findByLabelText("Name");
  act(() => useHosts.setState({ hosts: [] }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("a dirty editor whose host is deleted says so, cannot save, and only closes", async () => {
  useHosts.setState({ hosts: [{ id: "h1" } as never], loaded: true });
  render(<EditorFlyover />);
  editHost();
  await userEvent.type(await screen.findByLabelText("Name"), "x");
  act(() => useHosts.setState({ hosts: [] }));
  expect(screen.getByRole("alert")).toHaveTextContent("This host was deleted");
  expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.queryByText(/Discard/)).toBeNull();
});

it("a dirty folder editor whose folder moves says so", async () => {
  render(<EditorFlyover />);
  act(() => requestEditor({ kind: "folder", folder: ["prod", "db"] }));
  await userEvent.click(await screen.findByRole("checkbox", { name: "Forward my SSH agent" }));
  act(() => editorFolderMoved(["prod"]));
  expect(screen.getByRole("alert")).toHaveTextContent("This folder was moved");
  expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
});

it("switching editors A to B returns focus to B's invoker on close", async () => {
  render(
    <>
      <button onClick={() => requestEditor({ kind: "identity", id: null })}>A</button>
      <button onClick={() => requestEditor({ kind: "folder", folder: ["prod"] })}>B</button>
      <EditorFlyover />
    </>,
  );
  await userEvent.click(screen.getByRole("button", { name: "A" }));
  await userEvent.click(screen.getByRole("button", { name: "B" }));
  await screen.findByRole("checkbox", { name: "Forward my SSH agent" });
  await userEvent.click(screen.getByRole("button", { name: "Close editor" }));
  expect(screen.getByRole("button", { name: "B" })).toHaveFocus();
});

it("after Discard, focus returns to the control that opened the editor", async () => {
  render(
    <>
      <button onClick={() => requestEditor({ kind: "identity", id: null })}>A</button>
      <EditorFlyover />
    </>,
  );
  await userEvent.click(screen.getByRole("button", { name: "A" }));
  await userEvent.type(screen.getByLabelText("Name"), "x");
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await userEvent.click(await screen.findByRole("button", { name: "Discard" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "A" })).toHaveFocus());
});

it("the title is neutral until the host loads", async () => {
  vi.mocked(commands.getHost).mockReturnValueOnce(new Promise(() => {}));
  render(<EditorFlyover />);
  editHost();
  expect(screen.getByRole("dialog", { name: "Loading…" })).toBeInTheDocument();
});

it("the rail toggle does nothing while the flyover is open", () => {
  useUi.setState({ railOpen: true });
  act(() => requestEditor({ kind: "identity", id: null }));
  toggleRail();
  expect(useUi.getState().railOpen).toBe(true);
});
