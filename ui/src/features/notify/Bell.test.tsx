import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { Bell } from "./Bell";
import { EMPTY_COPY } from "./Panel";
import { DAY_MS, groupNotices, notify, useNotices, type NoticeInput } from "./store";

const base = { source: "prod-db", link: {}, actions: [] } satisfies Partial<NoticeInput>;
const ask = (title: string, extra: Partial<NoticeInput> = {}) =>
  act(() => notify.post({ ...base, kind: "action", title, ...extra }));
const note = (title: string, extra: Partial<NoticeInput> = {}) =>
  act(() => notify.post({ ...base, kind: "notice", title, ...extra }));

beforeEach(() => {
  useNotices.setState({ items: [] });
  useSessions.setState({ sessions: {} });
  useUi.setState({ active: "hosts" });
});

it("bell_counts_action_items_only_and_badge_hides_at_zero", () => {
  render(<Bell />);
  const bell = () => screen.getByRole("button", { name: /^Notifications/ });
  expect(bell()).toHaveAccessibleName("Notifications, none need an answer");
  expect(bell()).toHaveAttribute("aria-haspopup", "dialog");
  expect(bell()).toHaveAttribute("aria-expanded", "false");
  expect(bell().querySelector(".bell-badge")).toBeNull();
  note("Edit synced: app.conf");
  expect(bell().querySelector(".bell-badge")).toBeNull();
  ask("a already exists");
  ask("b already exists");
  expect(bell()).toHaveAccessibleName("Notifications, 2 need an answer");
  expect(bell().querySelector(".bell-badge")).toHaveTextContent("2");
});

it("live_region_announces_new_action_items_not_notices", () => {
  render(<Bell />);
  const live = screen.getByRole("status");
  note("Download failed: db-dump.sql.gz");
  expect(live).toHaveTextContent("");
  ask("app.4f1c.js already exists");
  expect(live).toHaveTextContent("Needs an answer: prod-db, app.4f1c.js already exists");
  expect(live).toHaveAttribute("aria-live", "polite");
  const id = useNotices.getState().items.find((n) => n.kind === "action")?.id ?? "";
  act(() => notify.resolve(id));
  expect(live).toHaveTextContent("");
});

it("body_link_opens_deep_link_and_actions_are_separate_buttons", async () => {
  const openTool = vi.fn();
  useUi.setState({ openTool });
  const run = vi.fn();
  ask("Allow Docker on web-01?", {
    link: { tab: "tool:run" },
    actions: [{ label: "Allow", run }],
    place: "Settings › Extensions › Docker",
  });
  render(<Bell />);
  await userEvent.click(screen.getByRole("button", { name: /^Notifications/ }));
  const panel = screen.getByRole("dialog", { name: "Notifications" });
  expect(panel).toHaveAttribute("aria-modal", "false");
  const body = within(panel).getByRole("button", { name: /^Allow Docker on web-01\?,/ });
  const allow = within(panel).getByRole("button", { name: "Allow" });
  // Actions sit beside the link, never inside it.
  expect(body.contains(allow)).toBe(false);
  expect(body).toHaveAttribute("title", "Opens Settings › Extensions › Docker");
  await userEvent.click(allow);
  expect(run).toHaveBeenCalledOnce();
  expect(openTool).not.toHaveBeenCalled();
  await userEvent.click(body);
  expect(openTool).toHaveBeenCalledWith("tool:run");
  // Following a link closes the panel.
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("action_items_cannot_be_dismissed", async () => {
  ask("Host key of db-jump changed · blocked");
  note("Vault locked");
  render(<Bell />);
  await userEvent.click(screen.getByRole("button", { name: /^Notifications/ }));
  expect(screen.queryByRole("button", { name: /Dismiss Host key/ })).toBeNull();
  const id = useNotices.getState().items.find((n) => n.kind === "action")?.id ?? "";
  act(() => notify.dismiss(id));
  expect(screen.getByText("Host key of db-jump changed · blocked")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Dismiss Vault locked" }));
  expect(screen.queryByText("Vault locked")).toBeNull();
  act(() => notify.resolve(id));
  expect(screen.queryByText("Host key of db-jump changed · blocked")).toBeNull();
});

it("empty_state_copy", async () => {
  render(<Bell />);
  await userEvent.click(screen.getByRole("button", { name: /^Notifications/ }));
  expect(screen.getByText("You're all caught up")).toBeInTheDocument();
  expect(EMPTY_COPY).toBe(
    "Transfers, connections, runs, key jobs, vault changes and extension questions show up here.",
  );
  expect(screen.getByText(EMPTY_COPY)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Mark all read" })).toHaveAttribute("aria-disabled", "true");
});

it("groups by need, then age; unread notices say so; mark all read clears them; Esc closes", async () => {
  ask("Replace?");
  note("fresh");
  note("old");
  act(() => {
    const items = useNotices.getState().items;
    useNotices.setState({ items: items.map((n) => (n.title === "old" ? { ...n, at: Date.now() - 2 * 3600_000 } : n)) });
  });
  render(<Bell />);
  await userEvent.click(screen.getByRole("button", { name: /^Notifications/ }));
  for (const [heading, text] of [
    ["Needs an answer", "Replace?"],
    ["Now", "fresh"],
    ["Earlier today", "old"],
  ] as const) {
    const g = screen.getByRole("heading", { name: heading }).closest("section") as HTMLElement;
    expect(within(g).getByRole("list")).toHaveTextContent(text);
  }
  expect(screen.getByRole("button", { name: "Unread: fresh, prod-db, now" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Mark all read" }));
  expect(screen.getByRole("button", { name: /^fresh,/ })).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.getByRole("button", { name: /^Notifications/ })).toHaveFocus();
});

it("notices older than a day are dropped, answers never expire; a key posts once", () => {
  const old = Date.now() - DAY_MS - 1;
  const mk = (kind: "action" | "notice", id: string) => ({ ...base, kind, title: id, id, at: old, read: false });
  const g = groupNotices([mk("action", "a"), mk("notice", "n")], Date.now());
  expect(g.ask.map((n) => n.id)).toEqual(["a"]);
  expect(g.now).toEqual([]);
  expect(g.earlier).toEqual([]);
  const one = notify.post({ ...base, kind: "notice", title: "x", key: "k" });
  expect(notify.post({ ...base, kind: "notice", title: "x", key: "k" })).toBe(one);
  expect(useNotices.getState().items).toHaveLength(1);
});
