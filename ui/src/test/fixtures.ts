// Shared test data. Mocks stay at the bindings seam (T-03); these only build the DTOs they return.
import type { VaultSummaryDto } from "../bindings";

/** An up-to-date team vault the user administers, with nothing waiting; `over` changes any field. */
export const vaultSummary = (over: Partial<VaultSummaryDto> = {}): VaultSummaryDto => ({
  id: "t1",
  name: "Platform team",
  remote: "git@git.example.com:platform/hopkeel-vault.git",
  role: "admin",
  state: { type: "UpToDate" },
  unverified: 0,
  conflicts: 0,
  read_only: false,
  attention: null,
  joining: null,
  ready_to_send: 0,
  helper_sign_in: false,
  ...over,
});
