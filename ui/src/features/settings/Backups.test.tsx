import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: {
    listBackups: vi.fn(),
    backUpNow: vi.fn(),
    restoreBackup: vi.fn(),
    vaultOverview: vi.fn(),
    syncNow: vi.fn(),
    appStatus: vi.fn(),
    unlock: vi.fn(),
    backupRunning: vi.fn(),
  },
}));
import { commands, type VaultOverviewDto } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { RestoreBackup, RestoredNote } from "../unlock/RestoreBackup";
import { UnlockScreen } from "../unlock/UnlockScreen";
import { Backups } from "./Backups";
import { backupDay, markRestored, restoredNote } from "./backupWhen";
import { vaultSummary } from "../../test/fixtures";

const at = (s: string) => Math.floor(Date.parse(s) / 1000);
const SAT = at("2026-12-05T09:03:00");
const SUN = at("2026-12-06T08:52:00");
// why: only the fields the loss list reads matter here.
const personal = vaultSummary({ id: "p", name: "personal", role: "owner", remote: null });

const reload = vi.fn();
beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal("location", { ...window.location, reload });
  sessionStorage.clear();
  useHosts.setState({ vaults: [personal] });
  vi.mocked(commands.listBackups).mockResolvedValue([{ at: SUN }, { at: SAT }]);
  // why: only the fields the loss list reads matter here.
  vi.mocked(commands.vaultOverview).mockResolvedValue({ unsynced: 0, members: [] } as unknown as VaultOverviewDto);
});
afterEach(() => vi.unstubAllGlobals());

it("backup_days_read_today_yesterday_then_the_weekday", () => {
  const now = new Date("2026-12-07T15:00:00");
  expect(backupDay(at("2026-12-07T09:14:00"), now)).toMatch(/^Today, /);
  expect(backupDay(SUN, now)).toMatch(/^Yesterday, /);
  expect(backupDay(SAT, now)).toMatch(/^Saturday, /);
});

it("backups_page_says_the_copies_are_on_this_disk_and_back_up_now_adds_one", async () => {
  render(<Backups />);
  expect(screen.getByText(/losing the computer loses them too/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "back up to a repository" })).toBeInTheDocument();
  const list = await screen.findByRole("list", { name: "Backups" });
  expect(within(list).getAllByRole("button", { name: "Restore…" })).toHaveLength(2);
  vi.mocked(commands.backUpNow).mockResolvedValue({ at: SUN + 9 });
  vi.mocked(commands.listBackups).mockResolvedValue([{ at: SUN + 9 }, { at: SUN }, { at: SAT }]);
  await userEvent.click(screen.getByRole("button", { name: "Back up now" }));
  expect(commands.backUpNow).toHaveBeenCalledTimes(1);
  expect(await within(list).findAllByRole("button", { name: "Restore…" })).toHaveLength(3);
});

it("restore_from_settings_lists_losses_needs_restore_typed_then_reloads_to_the_note", async () => {
  vi.mocked(commands.restoreBackup).mockResolvedValue({ at: SUN + 99 });
  render(<Backups />);
  const list = await screen.findByRole("list", { name: "Backups" });
  await userEvent.click(within(list).getAllByRole("button", { name: "Restore…" })[1]!);
  const dlg = await screen.findByRole("dialog", { name: /^Restore the backup from Saturday/ });
  expect(await within(dlg).findByText(/has no repository. Changes made since/)).toBeInTheDocument();
  const go = within(dlg).getByRole("button", { name: "Lock and restore" });
  expect(go).toBeDisabled();
  await userEvent.type(within(dlg).getByRole("textbox", { name: "To confirm, type restore" }), "restore");
  await userEvent.click(go);
  expect(commands.restoreBackup).toHaveBeenCalledWith(SAT);
  expect(restoredNote()).toBe(SAT);
  expect(reload).toHaveBeenCalledTimes(1);
});

it("lock_screen_offers_restore_only_with_a_backup_and_picks_then_confirms", async () => {
  vi.mocked(commands.listBackups).mockResolvedValueOnce([]);
  const { unmount } = render(<RestoreBackup />);
  await Promise.resolve();
  expect(screen.queryByRole("button", { name: "Restore a backup…" })).toBeNull();
  unmount();
  vi.mocked(commands.restoreBackup).mockResolvedValue({ at: SUN + 99 });
  render(<RestoreBackup />);
  await userEvent.click(await screen.findByRole("button", { name: "Restore a backup…" }));
  const pick = await screen.findByRole("dialog", { name: "Restore a backup" });
  await userEvent.click(within(pick).getAllByRole("radio")[1]!);
  await userEvent.click(within(pick).getByRole("button", { name: "Next" }));
  const dlg = await screen.findByRole("dialog", { name: /^Restore the backup from Saturday/ });
  await userEvent.type(within(dlg).getByRole("textbox", { name: "To confirm, type restore" }), "restore");
  await userEvent.click(within(dlg).getByRole("button", { name: "Restore" }));
  expect(commands.restoreBackup).toHaveBeenCalledWith(SAT);
  expect(reload).toHaveBeenCalledTimes(1);
});

it("the_note_after_a_restore_stays_until_an_unlock_works", async () => {
  markRestored(SAT);
  render(<RestoredNote />);
  expect(screen.getByRole("status")).toHaveTextContent(/Restored the backup from Saturday, .* at /);
  vi.mocked(commands.unlock).mockResolvedValue("Unlocked");
  render(<UnlockScreen onUnlocked={() => {}} />);
  await userEvent.type(screen.getByLabelText("Passphrase"), "old passphrase");
  await userEvent.click(screen.getByRole("button", { name: "Unlock" }));
  expect(restoredNote()).toBeNull();
});

it("a_slow_unlock_making_the_days_backup_says_backing_up", async () => {
  let done: (s: "Unlocked") => void = () => {};
  vi.mocked(commands.unlock).mockReturnValue(new Promise((r) => (done = r)));
  vi.mocked(commands.backupRunning).mockResolvedValue(true);
  render(<UnlockScreen onUnlocked={() => {}} />);
  await userEvent.type(screen.getByLabelText("Passphrase"), "old passphrase");
  await userEvent.click(screen.getByRole("button", { name: "Unlock" }));
  expect(screen.queryByText("Backing up…")).toBeNull();
  expect(await screen.findByText("Backing up…", {}, { timeout: 2500 })).toBeInTheDocument();
  done("Unlocked");
});

it("a_backup_dated_after_today_asks_to_check_the_clock", async () => {
  const later = Math.floor(Date.now() / 1000) + 400 * 86_400;
  vi.mocked(commands.listBackups).mockResolvedValue([{ at: later }, { at: SUN }]);
  render(<Backups />);
  expect(await screen.findByRole("note")).toHaveTextContent(/later than today: check this computer's clock/);
});

it("no_clock_note_when_every_backup_is_today_or_before", async () => {
  render(<Backups />);
  await screen.findByRole("list", { name: "Backups" });
  expect(screen.queryByRole("note")).toBeNull();
});
