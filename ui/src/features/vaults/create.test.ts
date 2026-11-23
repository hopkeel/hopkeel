import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({ commands: {} }));
import type { VaultSummaryDto } from "../../bindings";
import { createBlock, createVaultId, useHosts } from "../../state/hosts";
import { listCommands } from "../palette/commands";
import { useUi } from "../../state/ui";

const team = (over: Partial<VaultSummaryDto> = {}): VaultSummaryDto => ({
  id: "t1",
  name: "Team",
  remote: null,
  role: "member",
  state: { type: "UpToDate" },
  unverified: 0,
  conflicts: 0,
  read_only: false,
  attention: null,
  joining: null,
  ready_to_send: 0,
  admin_only_secrets: false,
  helper_sign_in: false,
  secret_folders: [],
  admin_only_outdated: false,
  ...over,
});
beforeEach(() => useHosts.setState({ vault: null, vaults: [], navVault: null }));

it("a create never depends on an unloaded vault: it waits with the reason", () => {
  expect(createVaultId()).toBeNull();
  expect(createBlock()).toBe("Choose a vault");
  useHosts.setState({ vault: { id: "p", name: "Personal" } });
  expect(createVaultId()).toBe("p");
  expect(createBlock()).toBeNull();
});

it("a team section's creates go there; a vanished or read-only vault blocks", () => {
  useHosts.setState({ vault: { id: "p", name: "Personal" }, vaults: [team()], navVault: "t1" });
  expect(createVaultId()).toBe("t1");
  useHosts.setState({ vaults: [team({ read_only: true })] });
  expect(createBlock()).toBe("This vault is read-only for you");
  // The section's vault is gone: never fall back to personal silently.
  useHosts.setState({ vaults: [] });
  expect(createVaultId()).toBeNull();
  expect(createBlock()).toBe("Choose a vault");
});

it("the palette offers Add team vault and New team vault, each opening its mode", () => {
  const all = listCommands();
  for (const [title, mode] of [
    ["Add team vault", "clone"],
    ["New team vault", "create"],
  ] as const) {
    const c = all.find((x) => x.title === title);
    expect(c).toBeDefined();
    void c!.run();
    expect(useUi.getState().editor).toEqual({ kind: "vault", mode });
  }
});
