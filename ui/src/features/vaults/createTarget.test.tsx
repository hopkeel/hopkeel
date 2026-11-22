// Owner R1 review F1: a create captures its vault when it opens. A vault switch while its editor is open never moves
// the save, and the editor says where it saves from its first line, Personal included.
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const TEAM = {
  id: "t1",
  name: "Platform team",
  remote: null,
  role: "admin",
  state: { type: "UpToDate" },
  unverified: 0,
  conflicts: 0,
  read_only: false,
};
vi.mock("../../bindings", () => ({
  commands: {
    saveIdentity: vi.fn(async () => "i9"),
    getIdentity: vi.fn(async () => ({
      id: "i1",
      label: "team-id",
      username: "ops",
      auth_type: "key",
      key_id: null,
      has_password: false,
    })),
    generateKey: vi.fn(async () => ({ id: "k9" })),
    saveSnippet: vi.fn(async () => "s9"),
    listSnippets: vi.fn(async () => []),
    firstSecret: vi.fn(async () => null),
    firstSecretDone: vi.fn(async () => null),
    totpCode: vi.fn(async () => null),
    // The store's refresh after a save (an unhandled rejection without them, on m3 too).
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
  },
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { IdentityEditor } from "../hosts/IdentityEditor";
import { SnippetEditor } from "../snippets/SnippetEditor";
import { SnippetsTab } from "../snippets/SnippetsTab";
import { showVault } from "./store";

/** The "In <vault>" line: the form's note, before its first field. */
function firstLine(form: HTMLElement) {
  const note = within(form).getByRole("note");
  const field = within(form).getAllByRole("textbox")[0];
  expect(field && note.compareDocumentPosition(field) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  return note;
}

beforeEach(() => {
  vi.clearAllMocks();
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [{ ...TEAM, id: "p", name: "Personal", role: "owner" }, TEAM] as never,
    navVault: "t1",
    identities: [],
    keys: [],
  });
});

it("new_identity_saves_into_the_vault_it_opened_in_after_a_switch", async () => {
  render(<IdentityEditor target={{ id: null }} onClose={() => {}} onSaved={() => {}} />);
  // The first line says where it saves.
  const form = screen.getByRole("form", { name: "New identity" });
  expect(firstLine(form)).toHaveTextContent("In Platform team");
  await userEvent.type(screen.getByLabelText("Name"), "deploy");
  await userEvent.type(screen.getByLabelText("Username"), "ops");
  // Generate a key with it (the default), then look at Personal before saving.
  act(() => showVault("p"));
  expect(firstLine(form)).toHaveTextContent("In Platform team");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(commands.saveIdentity).toHaveBeenCalled());
  expect(vi.mocked(commands.generateKey).mock.calls[0]?.[3]).toBe("t1");
  expect(vi.mocked(commands.saveIdentity).mock.calls[0]?.[0]).toMatchObject({ vault_id: "t1" });
});

it("a_key_made_while_editing_an_identity_goes_to_that_identitys_vault", async () => {
  // Personal is open, but the identity being edited lives in the team vault (R1-4).
  useHosts.setState({
    navVault: null,
    identities: [{ id: "i1", label: "team-id", username: "ops", auth_type: "key", vault_id: "t1" }] as never,
  });
  render(<IdentityEditor target={{ id: "i1" }} onClose={() => {}} onSaved={() => {}} />);
  await waitFor(() => expect(screen.getByLabelText("Name")).toHaveValue("team-id"));
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(commands.generateKey).toHaveBeenCalled());
  expect(vi.mocked(commands.generateKey).mock.calls[0]?.[3]).toBe("t1");
});

it("new_identity_in_personal_says_so", () => {
  useHosts.setState({ navVault: null });
  render(<IdentityEditor target={{ id: null }} onClose={() => {}} onSaved={() => {}} />);
  expect(firstLine(screen.getByRole("form", { name: "New identity" }))).toHaveTextContent("In Personal");
});

it("new_snippet_saves_into_the_vault_it_opened_in_after_a_switch", async () => {
  render(<SnippetEditor snippet={null} onDone={() => {}} asking={false} setAsking={() => {}} />);
  const form = screen.getByRole("form", { name: "New snippet" });
  expect(firstLine(form)).toHaveTextContent("In Platform team");
  await userEvent.type(screen.getByLabelText("Name"), "uptime");
  await userEvent.type(screen.getByLabelText("Text"), "uptime");
  act(() => showVault("p"));
  await userEvent.click(screen.getByRole("button", { name: "Create snippet" }));
  await waitFor(() => expect(commands.saveSnippet).toHaveBeenCalled());
  expect(vi.mocked(commands.saveSnippet).mock.calls[0]?.[0]).toMatchObject({ vault_id: "t1" });
});

// Review round 2 (R1-1): the Snippets tab keeps its new-snippet form mounted. Untouched, it follows the open vault;
// from the first edit it keeps the vault it had then.
it("snippets_tab_empty_form_follows_the_open_vault", async () => {
  useHosts.setState({ navVault: null });
  render(<SnippetsTab />);
  const form = await screen.findByRole("form", { name: "New snippet" });
  expect(firstLine(form)).toHaveTextContent("In Personal");
  act(() => showVault("t1"));
  expect(firstLine(form)).toHaveTextContent("In Platform team");
  await userEvent.type(screen.getByLabelText("Name"), "uptime");
  await userEvent.type(screen.getByLabelText("Text"), "uptime");
  await userEvent.click(screen.getByRole("button", { name: "Create snippet" }));
  await waitFor(() => expect(commands.saveSnippet).toHaveBeenCalled());
  expect(vi.mocked(commands.saveSnippet).mock.calls[0]?.[0]).toMatchObject({ vault_id: "t1" });
});

it("snippets_tab_typed_form_keeps_its_vault_and_blocks_when_that_vault_goes", async () => {
  render(<SnippetsTab />);
  const form = await screen.findByRole("form", { name: "New snippet" });
  await userEvent.type(screen.getByLabelText("Name"), "uptime");
  // Typed in Platform team: switching to Personal never moves it.
  act(() => showVault("p"));
  expect(firstLine(form)).toHaveTextContent("In Platform team");
  // The team vault is removed from this computer: the create is blocked and says why.
  act(() => useHosts.setState({ vaults: useHosts.getState().vaults.filter((v) => v.id !== "t1") }));
  const create = screen.getByRole("button", { name: "Create snippet" });
  expect(create).toBeDisabled();
  expect(create).toHaveAttribute("title", "This vault is no longer open");
  expect(commands.saveSnippet).not.toHaveBeenCalled();
});
