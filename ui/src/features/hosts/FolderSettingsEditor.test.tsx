import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));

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

it("Save says Saving… (disabled) until the folder's settings are saved", async () => {
  let done: () => void = () => {};
  vi.mocked(commands.saveFolderSettings).mockImplementationOnce(() => new Promise((r) => (done = () => r(null))));
  useHosts.setState({ identities: [], hosts: [], vault: { id: "v", name: "personal" } });
  render(<FolderSettingsEditor folder={["prod", "db"]} onClose={() => {}} onSaved={() => {}} />);
  await userEvent.click(await screen.findByRole("checkbox", { name: "Forward my SSH agent" }));
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByRole("button", { name: "Saving…" })).toBeDisabled();
  done();
  await waitFor(() => expect(toastTexts()).toEqual(["Saved db"]));
});
