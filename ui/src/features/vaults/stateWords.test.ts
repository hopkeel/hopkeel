// Owner R2: the vault menu is where vaults out of view show their state; "N to send" never hides one that needs a look.
import { expect, it } from "vitest";
import type { SyncStateDto, VaultSummaryDto } from "../../bindings";
import { stateWords } from "./VaultMenu";

const v = (state: SyncStateDto, over: Partial<VaultSummaryDto> = {}): VaultSummaryDto => ({
  id: "t2",
  name: "Infra Team",
  remote: "git@git.example.com:infra/v.git",
  role: "member",
  state,
  unverified: 0,
  conflicts: 0,
  read_only: false,
  attention: null,
  joining: null,
  ready_to_send: 2,
  helper_sign_in: false,
  ...over,
});

it("a_vault_out_of_view_keeps_its_loud_state_over_ready_to_send", () => {
  expect(stateWords(v({ type: "UpToDate" }))).toBe("2 to send");
  expect(stateWords(v({ type: "Conflicts", paths: ["hosts/a.toml"] }))).toBe("Conflicts");
  expect(stateWords(v({ type: "WaitingForReview", unverified: 1 }))).toBe("Waiting for review");
  expect(stateWords(v({ type: "LocalChangesRefused", count: 1, reason: "r" }))).toBe("Changes refused");
  expect(stateWords(v({ type: "HistoryRewritten" }))).toBe("History rewritten");
  expect(stateWords(v({ type: "PushFailed", reason: "x" }))).toBe("Sending failed");
  expect(stateWords(v({ type: "UpToDate" }, { helper_sign_in: true }))).toBe("Sign in to sync");
  // A loud state wins over "Sign in to sync" too (owner R2 F7).
  expect(stateWords(v({ type: "Conflicts", paths: ["a"] }, { helper_sign_in: true }))).toBe("Conflicts");
});

it("refused_changes_win_over_ready_to_send", () => {
  expect(stateWords(v({ type: "ChangesRefused", refused: 1 }))).toBe("Changes refused");
});
