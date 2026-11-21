import { beforeEach, expect, it, vi } from "vitest";
import { useUi } from "../../state/ui";
import { useVaultTab } from "../vaults/store";
import { openDeepLink } from "./deepLink";

beforeEach(() => useUi.setState({ active: "hosts", openTool: vi.fn() }));

it("a vault link opens the Vault tab on its vault and section, not Hosts", () => {
  openDeepLink({ vault: { id: "t1", section: "settings" } });
  expect(useUi.getState().openTool).toHaveBeenCalledWith("tool:vault");
  expect(useVaultTab.getState().tab).toEqual({ id: "t1", section: "settings" });
});

it("a section that has not landed opens Overview", () => {
  openDeepLink({ vault: { id: "t1", section: "activity" } });
  expect(useVaultTab.getState().tab).toEqual({ id: "t1", section: "overview" });
  // Changes has landed (Task 16).
  openDeepLink({ vault: { id: "t1", section: "changes", change: "e03aa91" } });
  expect(useVaultTab.getState().tab).toEqual({ id: "t1", section: "changes" });
});
