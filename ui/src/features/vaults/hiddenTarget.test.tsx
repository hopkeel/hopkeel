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
import { showVault } from "./store";

beforeEach(() => {
  useHosts.setState({ vaults: [], navVault: null, vault: null, hosts: [] });
  useUi.setState({ active: "hosts" });
  showEditor(null);
});

const openTeam = async () => {
  const view = render(<HostsTab onOpenTool={() => {}} />);
  await waitFor(() => expect(screen.getAllByRole("treeitem", { name: /^All hosts/ })).toHaveLength(1));
  act(() => showVault("t1"));
  await waitFor(() => expect(screen.getByRole("button", { name: "Open vault Platform team" })).toBeInTheDocument());
  return view;
};

it("one vault in view: creates go to the open vault, whichever tab they start from", async () => {
  await openTeam();
  expect(createVaultId()).toBe("t1");
  act(() => useUi.setState({ active: "tool:keychain" }));
  expect(createVaultId()).toBe("t1");
  act(() => showVault("p"));
  expect(createVaultId()).toBe("p");
});

it("the open vault outlives the Hosts tab; a team vault that is gone targets nothing", async () => {
  const { unmount } = await openTeam();
  unmount();
  expect(createVaultId()).toBe("t1");
  act(() => useHosts.setState({ vaults: useHosts.getState().vaults.filter((v) => v.id !== "t1") }));
  expect(createVaultId()).toBeNull();
});

it("a create says where it is saved: untouched it follows the open vault, typed it keeps its vault", async () => {
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [{ ...TEAM, id: "p", name: "Personal", role: "owner" }, TEAM] as never,
    navVault: "t1",
  });
  render(<SnippetEditor snippet={null} onDone={() => {}} asking={false} setAsking={() => {}} />);
  expect(screen.getByText("In Platform team")).toBeInTheDocument();
  // Untouched, the new-snippet form follows the open vault (R1 round 2, R1-1).
  act(() => useHosts.setState({ navVault: null }));
  expect(screen.getByText("In Personal")).toBeInTheDocument();
  // From the first edit it keeps that vault (R1 review F1): Platform team coming into view does not move it.
  fireEvent.change(screen.getByLabelText("Name"), { target: { value: "x" } });
  act(() => useHosts.setState({ navVault: "t1" }));
  expect(screen.getByText("In Personal")).toBeInTheDocument();
});
