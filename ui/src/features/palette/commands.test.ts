import { expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: {
    lock: vi.fn(async () => null),
    totpCode: vi.fn(async () => ({ code: "482913", remaining: 20, digits: 6, period: 30 })),
  },
}));
import type { HostSummary } from "../../bindings";
import { useHosts } from "../../state/hosts";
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

it("Copy one-time code copies the active tab's host code and is disabled without one", async () => {
  const writeText = vi.fn(async (_text: string) => {});
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  const host = { id: "h1", label: "prod-db", totp: true } as HostSummary; // only the fields the command reads
  useHosts.setState({ hosts: [host] });
  const cmd = listCommands().find((c) => c.title === "Copy one-time code");
  const plain = useSessions.getState().open({ quick: "a@b" });
  useUi.setState({ active: plain });
  expect(cmd?.disabled?.()).toBe(true);
  const id = useSessions.getState().open({ hostId: "h1" });
  useUi.setState({ active: id });
  expect(cmd?.disabled?.()).toBe(false);
  await cmd?.run();
  expect(writeText).toHaveBeenCalledWith("482913");
  useHosts.setState({ hosts: [{ ...host, totp: false }] });
  expect(cmd?.disabled?.()).toBe(true);
  vi.unstubAllGlobals();
});
