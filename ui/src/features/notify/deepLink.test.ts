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

it("an activity link lands on Activity with its change; Changes lands too", () => {
  openDeepLink({ vault: { id: "t1", section: "activity", change: "a41c9e2" } });
  expect(useVaultTab.getState().tab).toEqual({ id: "t1", section: "activity", change: "a41c9e2" });
  openDeepLink({ vault: { id: "t1", section: "changes" } });
  expect(useVaultTab.getState().tab).toEqual({ id: "t1", section: "changes" });
});
