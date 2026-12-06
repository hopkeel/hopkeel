import { expect, it } from "vitest";
import { readOnlyWhy } from "./readOnly";

it("says_why_a_vault_is_read_only_in_one_short_sentence", () => {
  expect(readOnlyWhy(undefined)).toBeNull();
  expect(readOnlyWhy({ read_only: false })).toBeNull();
  expect(readOnlyWhy({ read_only: true })).toBe("This vault is read-only on this device.");
  expect(readOnlyWhy({ read_only: true, read_only_reason: { type: "NewerFormat" } })).toBe(
    "Made by a newer version of Hopkeel. Update to edit it.",
  );
  expect(readOnlyWhy({ read_only: true, read_only_reason: { type: "NotAMember" } })).toBe(
    "This device isn't a member of this vault.",
  );
  expect(readOnlyWhy({ read_only: true, read_only_reason: { type: "FolderAccess", message: "long" } })).toBe(
    "Made with a test build of Hopkeel that had folder access.",
  );
  expect(readOnlyWhy({ read_only: true, read_only_reason: { type: "Recovered", message: "long" } })).toBe(
    "This device was recovered. Ask an admin to re-add it.",
  );
});
