import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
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
    localInfo: async () => ({ os: null, shell: "/bin/sh", home: "/home/me" }),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => [{ ...TEAM, id: "p", name: "Personal", role: "owner" }, TEAM]),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
    vaultLoadErrors: vi.fn(async () => []),
    listSnippets: vi.fn(async () => []),
    saveSnippet: vi.fn(async () => "s1"),
  },
}));
import { createVaultId, useHosts } from "../../state/hosts";
import { showEditor, useUi } from "../../state/ui";
import { SnippetEditor } from "../snippets/SnippetEditor";
import { HostsTab } from "../hosts/HostsTab";

beforeEach(() => {
  useHosts.setState({ vaults: [], navVault: null, vault: null, hosts: [] });
  useUi.setState({ active: "hosts" });
  showEditor(null);
});

const browseTeam = async () => {
  const view = render(<HostsTab onOpenTool={() => {}} />);
  await waitFor(() => expect(screen.getAllByRole("treeitem", { name: /^All hosts/ })).toHaveLength(2));
  fireEvent.click(screen.getAllByRole("treeitem", { name: /^All hosts/ })[1]!);
  await waitFor(() => expect(createVaultId()).toBe("t1"));
  return view;
};

it("after browsing a team section, creates started in another tab target the personal vault", async () => {
  await browseTeam();
  act(() => useUi.setState({ active: "tool:keychain" }));
  await waitFor(() => expect(createVaultId()).toBe("p"));
  act(() => useUi.setState({ active: "hosts" }));
  await waitFor(() => expect(createVaultId()).toBe("t1"));
});

it("leaving the Hosts tab for good resets the target", async () => {
  const { unmount } = await browseTeam();
  unmount();
  expect(createVaultId()).toBe("p");
});

it("a create whose target is a team vault says where it is saved", async () => {
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [{ ...TEAM, id: "p", name: "Personal", role: "owner" }, TEAM] as never,
    navVault: "t1",
  });
  render(<SnippetEditor snippet={null} onDone={() => {}} asking={false} setAsking={() => {}} />);
  expect(screen.getByText("Saved in: Platform team")).toBeInTheDocument();
  act(() => useHosts.setState({ navVault: null }));
  expect(screen.queryByText(/Saved in:/)).toBeNull();
});
