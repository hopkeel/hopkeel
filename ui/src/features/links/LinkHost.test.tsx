import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { DeepLinkDto } from "../../bindings";

const ev = vi.hoisted(() => ({ fire: null as null | (() => void) }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_e: string, f: () => void) => {
    ev.fire = f;
    return () => {};
  },
}));
vi.mock("../../bindings", () => ({ commands: { pendingDeepLink: vi.fn() }, LINK_EVENT: "deep-link" }));
const join = vi.hoisted(() => ({ openJoin: vi.fn() }));
vi.mock("../vaults/join/JoinVault", () => join);
import { commands } from "../../bindings";
import { useSessions } from "../../state/sessions";
import { LinkHost } from "./LinkHost";

const CONNECT: DeepLinkDto = {
  type: "Connect",
  vault_id: "V",
  host_id: "H",
  label: "prod-db",
  vault: "Platform team",
  target: "deploy@10.0.4.20",
  via: "bastion-eu",
};
const open = vi.fn();
beforeEach(() => {
  vi.clearAllMocks();
  useSessions.setState({ open });
});

it("connect_link_asks_first_and_nothing_dials_before_connect", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.pendingDeepLink).mockResolvedValueOnce(CONNECT);
  render(<LinkHost />);
  const d = await screen.findByRole("dialog", { name: "Open a session to prod-db in Platform team?" });
  expect(d).toHaveTextContent("deploy@10.0.4.20 · via bastion-eu");
  expect(d).toHaveTextContent("nothing connects until you choose");
  expect(open).not.toHaveBeenCalled();
  await user.click(within(d).getByRole("button", { name: "Cancel" }));
  expect(open).not.toHaveBeenCalled();
  // Another link (forwarded by a second launch): taken on the event, then Connect dials that host.
  vi.mocked(commands.pendingDeepLink).mockResolvedValueOnce(CONNECT);
  await act(async () => ev.fire?.());
  const again = await screen.findByRole("dialog", { name: /Open a session to prod-db/ });
  await user.click(within(again).getByRole("button", { name: "Connect" }));
  expect(open).toHaveBeenCalledWith({ hostId: "H" }, "prod-db");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

it("connect_confirm_escape_cancels", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.pendingDeepLink).mockResolvedValueOnce(CONNECT);
  render(<LinkHost />);
  await screen.findByRole("dialog", { name: /Open a session/ });
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(open).not.toHaveBeenCalled();
});

it("no_host_link_is_a_dismissible_notice_and_dials_nothing", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.pendingDeepLink).mockResolvedValueOnce({
    type: "Notice",
    message: "No host with this link in your vaults",
  });
  render(<LinkHost />);
  const n = await screen.findByRole("status");
  expect(n).toHaveTextContent("No host with this link in your vaults");
  expect(n).toHaveTextContent("Ask whoever sent it which vault it is in, or check Hosts.");
  expect(screen.queryByRole("dialog")).toBeNull();
  await user.click(within(n).getByRole("button", { name: "Dismiss notice" }));
  expect(screen.queryByRole("status")).toBeNull();
  expect(open).not.toHaveBeenCalled();
});

it("a_link_refused_at_cold_start_shows_once_the_window_is_ready", async () => {
  // Rust kept the refusal; the window takes it on mount (after unlock), not only on an event it missed.
  vi.mocked(commands.pendingDeepLink).mockResolvedValueOnce({
    type: "Notice",
    message: "link refused: unknown action",
  });
  render(<LinkHost />);
  expect(await screen.findByRole("status")).toHaveTextContent("This link was refused");
});

it("join_link_opens_the_join_flyover_prefilled", async () => {
  vi.mocked(commands.pendingDeepLink).mockResolvedValueOnce({
    type: "Join",
    invite: "hopkeel://join?v=1&code=X",
    url: "git@x:y.git",
    admin: "SHA256:a",
  });
  render(<LinkHost />);
  await waitFor(() => expect(join.openJoin).toHaveBeenCalledWith({ text: "hopkeel://join?v=1&code=X" }));
  expect(open).not.toHaveBeenCalled();
});

it("a_join_link_closes_an_open_connect_confirm", async () => {
  vi.mocked(commands.pendingDeepLink).mockResolvedValueOnce(CONNECT);
  render(<LinkHost />);
  await screen.findByRole("dialog", { name: /Open a session/ });
  vi.mocked(commands.pendingDeepLink).mockResolvedValueOnce({
    type: "Join",
    invite: "hopkeel://join?v=1&code=X",
    url: "git@x:y.git",
    admin: "SHA256:a",
  });
  await act(async () => ev.fire?.());
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(join.openJoin).toHaveBeenCalled();
  expect(open).not.toHaveBeenCalled();
});
