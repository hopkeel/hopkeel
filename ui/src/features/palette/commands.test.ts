import { expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({ commands: { lock: vi.fn(async () => null) } }));
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { listCommands } from "./commands";

it("Lock vault resets the active tab and the open checklist, so no id outlives its session", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  useUi.setState({ active: id, cardsOpen: id, locks: 0 });
  await listCommands()
    .find((c) => c.id === "vault.lock")
    ?.run();
  expect(useSessions.getState().sessions).toEqual({});
  expect(useUi.getState()).toMatchObject({ active: "hosts", cardsOpen: null, locks: 1 });
});

it("Change passphrase… opens Settings and asks for the passphrase dialog", async () => {
  const openTool = vi.fn();
  useUi.setState({ openTool, settingsFocus: null });
  await listCommands()
    .find((c) => c.title === "Change passphrase…")
    ?.run();
  expect(openTool).toHaveBeenCalledWith("tool:settings");
  expect(useUi.getState().settingsFocus).toBe("passphrase");
});
