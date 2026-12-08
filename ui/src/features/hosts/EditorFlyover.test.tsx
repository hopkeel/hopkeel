import { act, render, renderHook, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));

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
    moveHost: vi.fn(async () => null),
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
    listVaults: vi.fn(async () => []),
  };
  return { fixed: fns };
});
vi.mock("../../bindings", () => ({
  // Anything not listed (lists, tunnels) resolves to an empty list.
  commands: new Proxy({}, { get: (_, k: string) => fixed[k] ?? (async () => []) }),
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import {
  editorFolderMoved,
  markEditorGone,
  requestEditor,
  showEditor,
  toggleRail,
  useRailShown,
  useUi,
} from "../../state/ui";
import { dropOn } from "./FolderTree";
import { EditorFlyover } from "./EditorFlyover";
import { recheckEditorKey } from "./IdentityEditor";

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
  expect(vi.mocked(commands.saveFolderSettings).mock.lastCall?.[2]).toMatchObject({ agent_forward: true });
});

it("the identity editor: a pasted key is dirty, and a fresh new identity starts empty", async () => {
  render(<EditorFlyover />);
  act(() => requestEditor({ kind: "identity", id: null }));
  expect(screen.getByRole("dialog", { name: "New identity" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("radio", { name: "Import file or paste" }));
  await userEvent.type(screen.getByLabelText("Paste a private key"), "-----BEGIN KEY");
  act(() => requestEditor({ kind: "identity", id: "i1" }));
  await userEvent.click(await screen.findByRole("button", { name: "Discard" }));
  expect(await screen.findByDisplayValue("root")).toBeInTheDocument();
  act(() => requestEditor({ kind: "identity", id: null }));
  await userEvent.click(screen.getByRole("radio", { name: "Import file or paste" }));
  expect(screen.getByLabelText("Paste a private key")).toHaveValue("");
});

it("the rail is hidden while the flyover is open, its toggle does nothing then, and it comes back as it was", () => {
  useUi.setState({ railOpen: true });
  const { result } = renderHook(() => useRailShown());
  expect(result.current).toBe(true);
  act(() => requestEditor({ kind: "identity", id: null }));
  expect(result.current).toBe(false);
  toggleRail();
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
  act(() => editorFolderMoved(["prod"], ["archive", "prod"]));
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

// Second pass A-I2: an editor whose entity changed under it (one rule with deleted): clean reloads, dirty is gone.
const prodHost = { id: "h1", folder: ["prod"] } as never;

it("a clean host editor left open across a folder move saves into the new folder, not the old one", async () => {
  useHosts.setState({ hosts: [prodHost], loaded: true });
  render(<EditorFlyover />);
  act(() => requestEditor({ kind: "host", id: "h1", folder: ["prod"] }));
  await screen.findByLabelText("Name");
  // The move is committed, then the list refreshes; the editor hears of it in between.
  const h = await commands.getHost("h1");
  vi.mocked(commands.getHost).mockResolvedValueOnce({ ...h, folder: ["archive", "prod"] });
  act(() => editorFolderMoved(["prod"], ["archive", "prod"]));
  await waitFor(() => expect(screen.getByLabelText("Folder")).toHaveValue("archive/prod"));
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(commands.saveHost).toHaveBeenLastCalledWith(expect.objectContaining({ folder: ["archive", "prod"] })),
  );
});

it("a dirty host editor left open across a folder move says so and cannot save", async () => {
  useHosts.setState({ hosts: [prodHost], loaded: true });
  render(<EditorFlyover />);
  editHost();
  await userEvent.type(await screen.findByLabelText("Name"), "x");
  act(() => editorFolderMoved(["prod"], ["archive", "prod"]));
  expect(screen.getByRole("alert")).toHaveTextContent("This host's folder was moved");
  expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
});

it("a new host's editor follows its folder when it moves", async () => {
  render(<EditorFlyover />);
  act(() => requestEditor({ kind: "host", id: null, folder: ["prod", "db"] }));
  await screen.findByLabelText("Name");
  act(() => editorFolderMoved(["prod"], ["archive", "prod"]));
  await waitFor(() => expect(screen.getByLabelText("Folder")).toHaveValue("archive/prod/db"));
});

// Second pass A-I3 (UI): an identity editor left open across a key rotation.
const keyed = (key_id: string) => ({
  id: "i1",
  label: "ops",
  username: "root",
  auth_type: "key",
  key_id,
  has_password: false,
});

it("a clean identity editor left open across a rotation reloads, and saving keeps the new key", async () => {
  useHosts.setState({ keys: [{ id: "k-old", label: "old" } as never, { id: "k-new", label: "new" } as never] });
  vi.mocked(commands.getIdentity)
    .mockResolvedValueOnce(keyed("k-old") as never)
    .mockResolvedValueOnce(keyed("k-new") as never)
    .mockResolvedValueOnce(keyed("k-new") as never);
  render(<EditorFlyover />);
  act(() => requestEditor({ kind: "identity", id: "i1" }));
  await screen.findByRole("dialog", { name: "Edit ops" });
  await act(() => recheckEditorKey());
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(commands.saveIdentity).toHaveBeenLastCalledWith(expect.objectContaining({ key_id: "k-new" }), "k-new"),
  );
});

it("a dirty identity editor left open across a rotation says so and cannot save", async () => {
  useHosts.setState({ keys: [{ id: "k-old", label: "old" } as never, { id: "k-new", label: "new" } as never] });
  vi.mocked(commands.getIdentity)
    .mockResolvedValueOnce(keyed("k-old") as never)
    .mockResolvedValueOnce(keyed("k-new") as never);
  render(<EditorFlyover />);
  act(() => requestEditor({ kind: "identity", id: "i1" }));
  await userEvent.type(await screen.findByLabelText("Name"), "x");
  await act(() => recheckEditorKey());
  expect(screen.getByRole("alert")).toHaveTextContent("This identity's key was rotated");
  expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
});

it("a rotation that switched nothing leaves the identity editor alone", async () => {
  vi.mocked(commands.getIdentity)
    .mockResolvedValueOnce(keyed("k-old") as never)
    .mockResolvedValueOnce(keyed("k-old") as never);
  render(<EditorFlyover />);
  act(() => requestEditor({ kind: "identity", id: "i1" }));
  await userEvent.type(await screen.findByLabelText("Name"), "x");
  await act(() => recheckEditorKey());
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getByRole("button", { name: "Save" })).toBeInTheDocument();
});

// P83: a host moved by drag (or Cut / Paste) under its open editor.
it("a clean host editor left open while its host is dragged to another folder saves into the new folder", async () => {
  useHosts.setState({ hosts: [prodHost], loaded: true });
  render(<EditorFlyover />);
  editHost();
  await screen.findByLabelText("Name");
  const h = await commands.getHost("h1");
  vi.mocked(commands.getHost).mockResolvedValue({ ...h, folder: ["staging"] });
  // The refresh after the move still lists the host (else the editor would see it deleted).
  const refresh = useHosts.getState().refresh;
  useHosts.setState({
    refresh: async () => useHosts.setState({ hosts: [{ id: "h1", folder: ["staging"] } as never] }),
  });
  useHosts.setState({ dragging: ["h1"] });
  await act(() => dropOn(["staging"]));
  expect(commands.moveHost).toHaveBeenCalledWith("h1", ["staging"]);
  // The fixture host has no label: the toast names it by id.
  expect(toastTexts()).toContain("Moved h1 to staging");
  await waitFor(() => expect(screen.getByLabelText("Folder")).toHaveValue("staging"));
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(commands.saveHost).toHaveBeenLastCalledWith(expect.objectContaining({ folder: ["staging"] })),
  );
  vi.mocked(commands.getHost).mockResolvedValue(h);
  useHosts.setState({ refresh });
});

it("a dirty host editor left open while its host is dragged away says where it went and cannot save", async () => {
  useHosts.setState({ hosts: [prodHost], loaded: true });
  render(<EditorFlyover />);
  editHost();
  await userEvent.type(await screen.findByLabelText("Name"), "x");
  useHosts.setState({ dragging: ["h1"] });
  await act(() => dropOn(["staging"]));
  expect(screen.getByRole("alert")).toHaveTextContent("This host was moved to staging");
  expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  expect(screen.getByRole("button", { name: "Close" })).toBeInTheDocument();
});

// P84: the in-place reload races an edit.
it("a reload that lands after the editor became dirty is ignored; the editor is gone instead", async () => {
  render(<EditorFlyover />);
  editHost();
  const name = await screen.findByLabelText("Name");
  const h = await commands.getHost("h1");
  let land: (v: typeof h) => void = () => {};
  vi.mocked(commands.getHost).mockReturnValueOnce(new Promise((r) => (land = r)));
  act(() => markEditorGone("This host was moved to staging", { kind: "host", id: "h1", folder: [] }));
  await userEvent.type(name, "x");
  await act(async () => land({ ...h, label: "renamed", folder: ["staging"] }));
  expect(screen.getByRole("alert")).toHaveTextContent("This host was moved to staging");
  expect(screen.getByLabelText("Name")).toHaveValue("db-1x");
  expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
});

it("a clean reload clears its pending reason", async () => {
  render(<EditorFlyover />);
  editHost();
  await screen.findByLabelText("Name");
  act(() => markEditorGone("This host was moved to staging", { kind: "host", id: "h1", folder: [] }));
  await waitFor(() => expect(useUi.getState().editorReloading).toBeNull());
  await userEvent.type(screen.getByLabelText("Name"), "x");
  expect(screen.queryByRole("alert")).toBeNull();
});

it("a drop onto the folder the host is already in moves nothing and leaves a dirty editor alone", async () => {
  // The refresh after the drop keeps the list as it is (else the editor would see its host deleted).
  const refresh = useHosts.getState().refresh;
  useHosts.setState({ hosts: [prodHost], loaded: true, refresh: async () => {} });
  vi.mocked(commands.moveHost).mockClear();
  render(<EditorFlyover />);
  editHost();
  await userEvent.type(await screen.findByLabelText("Name"), "x");
  useHosts.setState({ dragging: ["h1"] });
  await act(() => dropOn(["prod"]));
  expect(commands.moveHost).not.toHaveBeenCalled();
  expect(screen.queryByText(/was moved/)).toBeNull();
  expect(screen.getByRole("button", { name: "Save" })).toBeInTheDocument();
  useHosts.setState({ refresh });
});

it("a reload that fails clears its pending reason, so a later edit is not taken for a race", async () => {
  render(<EditorFlyover />);
  editHost();
  await screen.findByLabelText("Name");
  vi.mocked(commands.getHost).mockRejectedValueOnce({ kind: "Io", message: "disk gone", details: null });
  act(() => markEditorGone("This host was moved to staging", { kind: "host", id: "h1", folder: [] }));
  await waitFor(() => expect(useUi.getState().editorReloading).toBeNull());
});

it("an identity reload that fails clears its pending reason too", async () => {
  render(<EditorFlyover />);
  act(() => requestEditor({ kind: "identity", id: "i1" }));
  await screen.findByRole("dialog", { name: "Edit ops" });
  vi.mocked(commands.getIdentity).mockRejectedValueOnce({ kind: "Io", message: "disk gone", details: null });
  act(() => markEditorGone("This identity's key was rotated", { kind: "identity", id: "i1" }));
  await waitFor(() => expect(useUi.getState().editorReloading).toBeNull());
});
