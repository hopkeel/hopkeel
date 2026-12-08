import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: { vaultOverview: vi.fn(), resetComputer: vi.fn(), syncNow: vi.fn(), appStatus: vi.fn() },
}));
import { commands, type VaultOverviewDto, type VaultSummaryDto } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { lossesOf, ResetSection } from "./ResetComputer";
import { vaultSummary } from "../../test/fixtures";

const sum = (p: Partial<VaultSummaryDto>) =>
  vaultSummary({ id: "v", name: "Ops team", remote: "git@x:v", role: "member", ...p });
// why: only the fields lossesOf reads matter here; the rest of the overview is irrelevant to it.
const ov = (p: Partial<VaultOverviewDto>) => ({ unsynced: 0, members: [], ...p }) as VaultOverviewDto;

const personal = sum({ id: "p", name: "personal", role: "owner", remote: null });
const ops = sum({ id: "t1", role: "admin" });
const lab = sum({ id: "t2", name: "Lab" });

it("losses_name_only_what_this_computer_alone_holds", () => {
  const l = lossesOf([
    { s: personal, o: ov({}) },
    { s: ops, o: ov({ unsynced: 2, members: [{ name: "Ana", role: "admin", devices: 1 }] }) },
    { s: lab, o: ov({ members: [{ name: "Ana", role: "admin", devices: 1 }] }) },
  ]);
  expect(l.map((x) => `${x.name} ${x.text}`)).toEqual([
    "Personal vault has no repository. This computer holds its only copy: hosts, keys and passwords.",
    "Ops team has 2 changes that were never sent.",
    "Ops team has no other admin device. Nobody could add people or devices to it.",
  ]);
  // An overview that failed is said, never read as "nothing to lose".
  expect(lossesOf([{ s: lab, o: null }]).map((x) => `${x.name} ${x.text}`)).toEqual([
    "Lab couldn't be checked. It may hold changes that were never sent.",
  ]);
  // Two admin devices, a personal vault with a repository and nothing unsent: nothing to lose.
  expect(
    lossesOf([
      { s: sum({ ...personal, remote: "git@x:p" }), o: ov({}) },
      { s: ops, o: ov({ members: [{ name: "Ana", role: "admin", devices: 2 }] }) },
    ]),
  ).toEqual([]);
});

beforeEach(() => {
  vi.clearAllMocks();
  useHosts.setState({ vaults: [personal, ops] });
  vi.mocked(commands.vaultOverview).mockImplementation(async (id) =>
    id === "t1" ? ov({ unsynced: 1, members: [{ name: "Ana", role: "admin", devices: 2 }] }) : ov({}),
  );
});

it("reset_lists_the_losses_needs_reset_typed_then_reloads", async () => {
  const reload = vi.fn();
  vi.stubGlobal("location", { ...window.location, reload });
  vi.mocked(commands.resetComputer).mockResolvedValue({ at: 1, until: 2 });
  localStorage.clear();
  localStorage.setItem("hopkeel.theme", "dark");
  localStorage.setItem("other", "kept");
  render(<ResetSection />);
  await userEvent.click(screen.getByRole("button", { name: "Reset this computer…" }));
  const dlg = await screen.findByRole("dialog", { name: "Reset this computer?" });
  expect(await within(dlg).findByText(/has no repository/)).toBeInTheDocument();
  expect(within(dlg).getByText(/has 1 change that was never sent/)).toBeInTheDocument();
  const go = within(dlg).getByRole("button", { name: "Reset this computer" });
  expect(go).toBeDisabled();
  await userEvent.type(within(dlg).getByRole("textbox", { name: "To confirm, type reset" }), "reset");
  expect(commands.resetComputer).not.toHaveBeenCalled();
  await userEvent.click(go);
  expect(commands.resetComputer).toHaveBeenCalledWith('{"hopkeel.theme":"dark"}');
  expect(localStorage.getItem("hopkeel.theme")).toBeNull();
  expect(localStorage.getItem("other")).toBe("kept");
  expect(reload).toHaveBeenCalledTimes(1);
  vi.unstubAllGlobals();
  localStorage.clear();
});

it("send_now_sends_and_checks_again", async () => {
  vi.mocked(commands.syncNow).mockResolvedValue({ type: "UpToDate" });
  render(<ResetSection />);
  await userEvent.click(screen.getByRole("button", { name: "Reset this computer…" }));
  const dlg = await screen.findByRole("dialog", { name: "Reset this computer?" });
  vi.mocked(commands.vaultOverview).mockResolvedValue(ov({ members: [{ name: "Ana", role: "admin", devices: 2 }] }));
  await userEvent.click(await within(dlg).findByRole("button", { name: "Send now" }));
  expect(commands.syncNow).toHaveBeenCalledWith("t1");
  expect(await within(dlg).findByText(/has no repository/)).toBeInTheDocument();
  expect(within(dlg).queryByText(/never sent/)).toBeNull();
});

it("a_failed_reset_that_locked_the_app_goes_to_the_lock_screen", async () => {
  const onLocked = vi.fn();
  useUi.setState({ onLocked });
  vi.mocked(commands.resetComputer).mockRejectedValue({ kind: "Io", message: "the folder is in use", details: null });
  vi.mocked(commands.appStatus).mockResolvedValue("Locked");
  render(<ResetSection />);
  await userEvent.click(screen.getByRole("button", { name: "Reset this computer…" }));
  const dlg = await screen.findByRole("dialog", { name: "Reset this computer?" });
  await userEvent.type(within(dlg).getByRole("textbox", { name: "To confirm, type reset" }), "reset");
  await userEvent.click(within(dlg).getByRole("button", { name: "Reset this computer" }));
  expect(onLocked).toHaveBeenCalledTimes(1);
});
