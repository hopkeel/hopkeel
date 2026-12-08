import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

// Each test is a fresh app run: the once-per-run decision lives in the module.
async function run() {
  vi.resetModules();
  const wn = await import("./whatsNewState");
  const { WhatsNew } = await import("./WhatsNew");
  return { ...wn, WhatsNew };
}

beforeEach(() => localStorage.clear());

it("a_fresh_install_shows_nothing_and_records_this_version", async () => {
  const { LAST_KEY, WhatsNew, noteFirstStatus, showOnLaunch, useWhatsNew } = await run();
  noteFirstStatus("Setup");
  showOnLaunch();
  render(<WhatsNew />);
  expect(useWhatsNew.getState().view).toBeNull();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(localStorage.getItem(LAST_KEY)).toBe(APP_VERSION);
});

it("a_new_install_quit_before_its_first_unlock_still_shows_nothing_next_time", async () => {
  const first = await run();
  first.noteFirstStatus("Setup");
  // Quit on the recovery key screen: showOnLaunch never ran. The next launch finds a vault, locked.
  const next = await run();
  next.noteFirstStatus("Locked");
  next.showOnLaunch();
  expect(next.useWhatsNew.getState().view).toBeNull();
});

it("the_first_launch_after_an_update_shows_what_changed_once", async () => {
  const { LAST_KEY, WhatsNew, noteFirstStatus, showOnLaunch } = await run();
  localStorage.setItem(LAST_KEY, "0.1.0");
  noteFirstStatus("Locked");
  showOnLaunch();
  render(<WhatsNew />);
  expect(screen.getByRole("dialog", { name: "What's new in Hopkeel" })).toBeInTheDocument();
  expect(screen.getByText("Since you last opened Hopkeel, on 0.1.0.")).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: /^0\.1\.1/ })).toBeInTheDocument();
  expect(screen.queryByRole("heading", { name: /^0\.1\.0/ })).toBeNull();
  expect(screen.getByText("Open it again from Settings › About › What's new.")).toBeInTheDocument();
  expect(localStorage.getItem(LAST_KEY)).toBe(APP_VERSION);
  await userEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  // Once per run: a second unlock shows nothing.
  showOnLaunch();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("about_reopens_it_with_this_version_first", async () => {
  const { WhatsNew, openWhatsNew } = await run();
  render(<WhatsNew />);
  act(openWhatsNew);
  expect(screen.getByRole("dialog", { name: `What's new in Hopkeel ${APP_VERSION}` })).toBeInTheDocument();
  expect(screen.getByText("This version first, then the earlier ones below it.")).toBeInTheDocument();
  expect(screen.getAllByRole("heading", { level: 3 })[0]).toHaveTextContent(APP_VERSION);
  expect(screen.queryByText(/Unreleased/)).toBeNull();
});
