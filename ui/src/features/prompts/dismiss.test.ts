import { expect, it } from "vitest";
import { resetOnLock } from "../../state/ui";
import { dismissAttempt, isDismissed } from "./dismiss";

// Second pass A-M5: the record of cancelled attempts does not outlive the unlocked session.
it("a lock forgets cancelled attempts", () => {
  dismissAttempt("a-1");
  expect(isDismissed("a-1")).toBe(true);
  resetOnLock();
  expect(isDismissed("a-1")).toBe(false);
});
