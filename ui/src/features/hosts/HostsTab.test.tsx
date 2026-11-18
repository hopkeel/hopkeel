import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: {
    listHosts: vi.fn(async () => [
      { id: "h1", label: "db-1", folder: ["prod"], hostname: "10.0.0.1", port: 22, tags: [], chain_labels: [], username: "root", identity: null, auth: null },
      { id: "h2", label: "web", folder: ["staging"], hostname: "10.0.0.2", port: 22, tags: [], chain_labels: [], username: null, identity: null, auth: null },
    ]),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "v1", name: "personal" })),
    vaultLoadErrors: vi.fn(async () => []),
    getFolderSettings: vi.fn(async () => ({ identity: null, jump: null, env: null, startup_snippet: null, terminal: null })),
    moveHost: vi.fn(async () => null),
  },
}));
import { commands } from "../../bindings";
import { HostsTab } from "./HostsTab";

beforeEach(() => vi.mocked(commands.moveHost).mockClear());

it("drag host onto folder calls moveHost", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  const row = await screen.findByRole("row", { name: /^db-1\b/ });
  const target = screen.getByRole("treeitem", { name: /^staging/ });
  fireEvent.dragStart(row);
  fireEvent.dragOver(target);
  fireEvent.drop(target);
  await waitFor(() => expect(commands.moveHost).toHaveBeenCalledWith("h1", ["staging"]));
});

it("details follow the selected host and hint when none is selected", async () => {
  render(<HostsTab onOpenTool={() => {}} />);
  expect(await screen.findByText("Select a host to see its details")).toBeInTheDocument();
  fireEvent.click(await screen.findByRole("checkbox", { name: "Select db-1" }));
  const aside = screen.getByRole("complementary", { name: "Details" });
  expect(within(aside).getByText("10.0.0.1:22")).toBeInTheDocument();
  expect(within(aside).getByText("root")).toBeInTheDocument();
});
