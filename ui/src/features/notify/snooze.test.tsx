import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useUi } from "../../state/ui";
import { Bell } from "./Bell";
import { HOUR_MS, groupNotices, notify, pendingCount, useNotices, type NoticeInput } from "./store";

const base = { source: "prod-db", link: {}, actions: [] } satisfies Partial<NoticeInput>;
const post = (kind: NoticeInput["kind"], title: string, extra: Partial<NoticeInput> = {}) => {
  let id = "";
  act(() => {
    id = notify.post({ ...base, kind, title, ...extra });
  });
  return id;
};
const snooze = (id: string) => act(() => notify.snooze(id));
const wait = (ms: number) => act(() => void vi.advanceTimersByTime(ms));

beforeEach(() => {
  vi.useFakeTimers();
  useNotices.setState({ items: [] });
});
afterEach(() => vi.useRealTimers());

it("snooze_hides_for_an_hour_and_returns", () => {
  render(<Bell />);
  const id = post("action", "app.js already exists");
  snooze(id);
  expect(groupNotices(useNotices.getState().items, Date.now()).ask).toHaveLength(0);
  expect(screen.getByRole("status")).toHaveTextContent("");
  wait(HOUR_MS - 1);
  expect(groupNotices(useNotices.getState().items, Date.now()).ask).toHaveLength(0);
  wait(1);
  expect(groupNotices(useNotices.getState().items, Date.now()).ask.map((n) => n.id)).toEqual([id]);
  expect(screen.getByRole("status")).toHaveTextContent("Needs an answer: prod-db, app.js already exists");
});

it("snoozed_items_leave_the_badge_count", () => {
  render(<Bell />);
  const a = post("action", "a");
  post("action", "b");
  snooze(a);
  expect(pendingCount(useNotices.getState().items)).toBe(1);
  expect(screen.getByRole("button", { name: /^Notifications/ })).toHaveAccessibleName(
    "Notifications, 1 need an answer",
  );
});

it("resolving_a_snoozed_item_removes_it", () => {
  const id = post("action", "a");
  snooze(id);
  act(() => notify.resolve(id));
  wait(HOUR_MS);
  expect(useNotices.getState().items).toHaveLength(0);
});

it("keyed_repost_does_not_unsnooze", () => {
  const id = post("action", "Sign in to sync", { key: "sync" });
  snooze(id);
  expect(post("action", "Sign in to sync", { key: "sync" })).toBe(id);
  expect(pendingCount(useNotices.getState().items)).toBe(0);
  wait(HOUR_MS);
  expect(pendingCount(useNotices.getState().items)).toBe(1);
});

it("notices_have_no_snooze", async () => {
  vi.useRealTimers();
  const n = post("notice", "Edit synced");
  post("action", "app.js already exists");
  act(() => notify.snooze(n));
  expect(useNotices.getState().items.every((x) => !x.snoozedUntil)).toBe(true);
  render(<Bell />);
  await userEvent.click(screen.getByRole("button", { name: /^Notifications/ }));
  expect(screen.getAllByRole("button", { name: /^Snooze / })).toHaveLength(1);
  expect(screen.getByRole("button", { name: "Snooze app.js already exists for 1 hour" })).toHaveAttribute(
    "title",
    "Snooze app.js already exists for 1 hour",
  );
});

it("early_timer_still_wakes_the_item", () => {
  const id = post("action", "a");
  snooze(id);
  const spy = vi.spyOn(Date, "now").mockReturnValue(Date.now() + HOUR_MS - 1);
  wait(HOUR_MS);
  expect(pendingCount(useNotices.getState().items)).toBe(0);
  spy.mockRestore();
  wait(1);
  expect(pendingCount(useNotices.getState().items)).toBe(1);
});

it("locking_brings_snoozed_items_back", () => {
  snooze(post("action", "a"));
  act(() => useUi.setState((s) => ({ locks: s.locks + 1 })));
  expect(pendingCount(useNotices.getState().items)).toBe(1);
});

it("focus_stays_in_the_panel_after_snooze_and_dismiss", async () => {
  vi.useRealTimers();
  post("action", "a");
  post("notice", "n");
  render(<Bell />);
  await userEvent.click(screen.getByRole("button", { name: /^Notifications/ }));
  const panel = screen.getByRole("dialog");
  await userEvent.click(screen.getByRole("button", { name: "Snooze a for 1 hour" }));
  expect(panel).toContainElement(document.activeElement as HTMLElement);
  await userEvent.click(screen.getByRole("button", { name: "Dismiss n" }));
  expect(document.activeElement).toBe(panel);
  await userEvent.keyboard("{Escape}");
  expect(screen.queryByRole("dialog")).toBeNull();
});
