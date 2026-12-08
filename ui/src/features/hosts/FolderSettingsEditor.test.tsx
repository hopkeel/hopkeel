import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);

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
vi.mock("../../bindings", () => ({
  commands: {
    getFolderSettings: vi.fn(async (_v: string, f: string[]) =>
      f.length === 1 ? { ...empty, agent_forward: true } : empty,
    ),
    saveFolderSettings: vi.fn(async () => null),
    totpCode: vi.fn(async () => null),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "v", name: "personal" })),
    listVaults: vi.fn(async () => []),
  },
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { FolderSettingsEditor } from "./FolderSettingsEditor";

it("the agent row inherits from the folder above, shows the warning, and saves an override", async () => {
  useHosts.setState({ identities: [], hosts: [], vault: { id: "v", name: "personal" } });
  render(<FolderSettingsEditor folder={["prod", "db"]} onClose={() => {}} onSaved={() => {}} />);
  const box = await screen.findByRole("checkbox", { name: "Forward my SSH agent" });
  expect(box).toBeChecked();
  expect(screen.getByRole("group", { name: "Agent forwarding" })).toHaveTextContent("from prod");
  expect(screen.getByText(/Anyone with root on this host/)).toBeInTheDocument();
  await userEvent.click(box);
  expect(screen.queryByText(/Anyone with root on this host/)).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(vi.mocked(commands.saveFolderSettings).mock.lastCall![2]).toMatchObject({ agent_forward: false });
  expect(toastTexts()).toContain("Saved db");
});
