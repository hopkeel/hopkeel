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
import { useRuns } from "../snippets/runs";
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

it("Browse files for this host is greyed with a reason on a Local tab, and names the host it will browse", () => {
  const cmd = listCommands().find((c) => c.id === "files.browse");
  expect(cmd?.shortcut).toBe("Ctrl+Shift+E");
  const local = useSessions.getState().open({ local: true }, "This device");
  useUi.setState({ active: local });
  expect(cmd?.disabled?.()).toBe(true);
  expect(cmd?.note?.()).toBe("Open or select a host first");
  const ssh = useSessions.getState().open({ hostId: "h1" }, "prod-db");
  useUi.setState({ active: ssh });
  // Still connecting: Files has no route yet, so the pane would open empty.
  expect(cmd?.disabled?.()).toBe(true);
  expect(cmd?.note?.()).toBe("Connect to this host first");
  useSessions.getState().markUp(ssh, "b1");
  expect(cmd?.disabled?.()).toBe(false);
  expect(cmd?.note?.()).toBe("prod-db");
  // On Hosts it browses the one selected host.
  useHosts.setState({ hosts: [{ id: "h1", label: "prod-db" } as HostSummary] }); // only the fields the command reads
  useUi.setState({ active: "hosts" });
  useRuns.setState({ selected: [] });
  expect(cmd?.disabled?.()).toBe(true);
  useRuns.setState({ selected: ["h1"] });
  expect(cmd?.note?.()).toBe("prod-db");
  useRuns.setState({ selected: [] });
});

it("New host and Settings show their shortcuts", () => {
  const byId = (id: string) => listCommands().find((c) => c.id === id);
  expect(byId("host.new")?.shortcut).toBe("Ctrl+Shift+N");
  expect(byId("settings.open")?.shortcut).toBe("Ctrl+,");
});

it("the terminal text menu's Copy, Paste, Select all and Clear are in the palette for the focused terminal only", async () => {
  const { registerTermActions } = await import("../terminal/termActions");
  const titles = ["Copy terminal selection", "Paste into terminal", "Select all in terminal", "Clear terminal"];
  const find = (t: string) => listCommands().find((c) => c.title === t);
  useUi.setState({ active: "hosts" });
  for (const t of titles) expect(find(t)).toBeUndefined();
  const id = useSessions.getState().open({ quick: "a@b" });
  let selected = false;
  const did: string[] = [];
  const off = registerTermActions(id, {
    hasSelection: () => selected,
    copy: () => did.push("copy"),
    paste: () => did.push("paste"),
    pasteSelection: () => did.push("pasteSelection"),
    selectAll: () => did.push("selectAll"),
    clear: () => did.push("clear"),
    find: () => did.push("find"),
  });
  useUi.setState({ active: id });
  // Still connecting: a paste would be dropped, so it is not offered.
  expect(find("Paste into terminal")).toBeUndefined();
  useSessions.getState().markUp(id, "back-1");
  expect(find("Copy terminal selection")?.disabled?.()).toBe(true);
  expect(find("Copy terminal selection")?.note?.()).toBe("Select text first");
  selected = true;
  expect(find("Copy terminal selection")?.disabled?.()).toBe(false);
  for (const t of titles) await find(t)?.run();
  expect(did).toEqual(["copy", "paste", "selectAll", "clear"]);
  off();
});

it("each_team_vault_has_its_own_vault_and_member_commands_and_the_recovery_key_opens_security", async () => {
  const { vaultSummary } = await import("../../test/fixtures");
  useHosts.setState({
    vaults: [
      vaultSummary({ id: "p", name: "Personal", role: "owner" }),
      vaultSummary({ id: "t1", name: "Platform team", role: "member" }),
    ],
  });
  const c = listCommands();
  const titles = c.filter((x) => x.group).map((x) => `${x.group}: ${x.title}`);
  expect(titles).toEqual(
    expect.arrayContaining([
      "Vaults: Open Platform team",
      "Vaults: Sync Platform team now",
      "Vaults: Vault settings: Platform team",
      "Members: Invite to Platform team…",
      "Members: Members & access: Platform team",
      "Devices and recovery: Add a device…",
      "Devices and recovery: Recovery key…",
      "Devices and recovery: Make a new recovery key…",
    ]),
  );
  expect(titles.some((t) => t.includes("Personal"))).toBe(false);
  const invite = c.find((x) => x.id === "members.invite.t1");
  expect([invite?.disabled?.(), invite?.note?.()]).toEqual([true, "Only admins invite"]);
  const openTool = vi.fn();
  useUi.setState({ openTool, settingsFocus: null });
  await c.find((x) => x.id === "recovery.key")?.run();
  expect([openTool.mock.calls[0]?.[0], useUi.getState().settingsFocus]).toEqual(["tool:settings", "security"]);
});
