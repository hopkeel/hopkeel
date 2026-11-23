import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { JoinRequestDto, VaultSummaryDto } from "../../../bindings";

vi.mock("../../../bindings", () => ({
  commands: {
    // Nearby off (its default): the screens call nothing that opens a socket.
    getNearbySetting: vi.fn(async () => false),
    readInvite: vi.fn(),
    joinVault: vi.fn(),
    myKeys: vi.fn(async () => ({
      name: "Marco",
      devices: [{ name: "marco-laptop", fingerprint: "SHA256:Pq6s Jd0w 3nLx Bv7r" }],
      fingerprint: "SHA256:Pq6s Jd0w 3nLx Bv7r",
      recovery: "SHA256:Rc1",
    })),
    listInvites: vi.fn(async () => []),
    previewAccess: vi.fn(async () => ({ secrets: 46 })),
    approveJoin: vi.fn(async () => ({ secrets: 46 })),
    revokeInvite: vi.fn(async () => null),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
  },
  JOIN_EVENT: "join-request",
}));
import { commands } from "../../../bindings";
import { useHosts } from "../../../state/hosts";
import { useUi } from "../../../state/ui";
import { Panel } from "../../notify/Panel";
import { useNotices } from "../../notify/store";
import { JoinHost, onJoin } from "./JoinHost";
import { JoinVault, openJoin, peekJoinPrefill } from "./JoinVault";
import { EditorFlyover } from "../../hosts/EditorFlyover";
import { receivedNearby } from "../../nearby/useNearby";

const TEXT = "hopkeel://join?v=1&url=git%40git.example.com%3Aplatform%2Fv.git&admin=SHA256%3A4dQk&code=K7F4QX92MT";
const team = (over: Partial<VaultSummaryDto> = {}): VaultSummaryDto => ({
  id: "t1",
  name: "Platform team",
  remote: "git@git.example.com:platform/v.git",
  role: "member",
  state: { type: "UpToDate" },
  unverified: 0,
  conflicts: 0,
  read_only: true,
  attention: null,
  joining: "waiting",
  ready_to_send: 0,
  admin_only_secrets: false,
  helper_sign_in: false,
  secret_folders: [],
  admin_only_outdated: false,
  ...over,
});

beforeEach(() => {
  vi.clearAllMocks();
  useNotices.setState({ items: [] });
  useHosts.setState({ vaults: [], identities: [], loaded: true, refresh: vi.fn(async () => {}) });
  vi.mocked(commands.readInvite).mockImplementation(async (t) =>
    t === TEXT
      ? { url: "git@git.example.com:platform/v.git", admin: "SHA256:4dQk 9Fz2 mT7e Lw0a", ca: false }
      : Promise.reject({ kind: "InvalidInput", message: "unknown link parameter", details: null }),
  );
});

it("join_checks_the_pasted_invite_then_waits_for_approval", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.joinVault).mockImplementation(async () => {
    useHosts.setState({ vaults: [team()] });
    return team();
  });
  render(<JoinVault onClose={vi.fn()} />);
  const fly = screen.getByRole("dialog", { name: "Join team vault" });
  expect(within(fly).getByRole("button", { name: "Join" })).toBeDisabled();
  await user.type(within(fly).getByRole("textbox", { name: "Invite" }), "junk");
  expect(await within(fly).findByRole("alert")).toHaveTextContent("unknown link parameter");
  await user.clear(within(fly).getByRole("textbox", { name: "Invite" }));
  await user.click(within(fly).getByRole("textbox", { name: "Invite" }));
  await user.paste(TEXT);
  const inv = await within(fly).findByRole("region", { name: /This invite/ });
  // The chip is a word with its check, not colour alone.
  expect(within(inv).getByText("Valid")).toBeInTheDocument();
  expect(inv).toHaveTextContent("git@git.example.com:platform/v.git");
  expect(inv).toHaveTextContent("SHA256:4dQk 9Fz2 mT7e Lw0a");
  expect(within(fly).getByRole("radio", { name: "SSH agent" })).toBeInTheDocument();
  await user.click(within(fly).getByRole("button", { name: "Join" }));
  expect(commands.joinVault).toHaveBeenCalledWith(TEXT, { type: "Agent" }, null);
  const steps = await screen.findByRole("region", { name: "Joining" });
  expect(steps).toHaveTextContent("Waiting for an admin to approve…");
  await waitFor(() => expect(steps).toHaveTextContent("Asked as marco-laptop · SHA256:Pq6s Jd0w 3nLx Bv7r"));
  // A round's Declined shows here as it happens.
  act(() =>
    useHosts.setState({
      vaults: [team({ joining: "declined", ready_to_send: 0, admin_only_secrets: false, helper_sign_in: false })],
    }),
  );
  expect(screen.getByRole("dialog", { name: "Join team vault" })).toHaveTextContent("was declined");
});

it("join_state_survives_a_restart_from_the_vault_summary", () => {
  useHosts.setState({ vaults: [team()] });
  openJoin({ vaultId: "t1" });
  render(<JoinVault onClose={vi.fn()} />);
  expect(screen.getByRole("region", { name: "Joining" })).toHaveTextContent("Waiting for an admin to approve…");
});

it("join_admin_key_mismatch_stops_with_only_close", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.joinVault).mockRejectedValue({
    kind: "PinMismatch",
    message: "this vault was not created by the admin who sent the invite",
    details: null,
  });
  openJoin({ text: TEXT });
  render(<JoinVault onClose={vi.fn()} />);
  const fly = screen.getByRole("dialog", { name: "Join team vault" });
  expect(within(fly).getByRole("textbox", { name: "Invite" })).toHaveValue(TEXT);
  await within(fly).findByRole("region", { name: /This invite/ });
  await user.click(within(fly).getByRole("button", { name: "Join" }));
  const alert = await screen.findByRole("alert");
  const stop = screen.getByRole("dialog", { name: "Join team vault" });
  expect(alert).toHaveTextContent("Stopped");
  expect(alert).toHaveTextContent("The vault's admin key doesn't match your invite. Don't continue");
  expect(stop).toHaveTextContent("Nothing was saved and you were not added.");
  expect(stop).toHaveTextContent("Your invite");
  // Only Close (and the flyover's ×): no way on.
  expect(within(stop).queryByRole("button", { name: "Join" })).toBeNull();
  expect(within(stop).getAllByRole("button", { name: /^Close/ })).toHaveLength(2);
});

const REQ: JoinRequestDto = {
  request_id: "r1",
  digest: "d1",
  name: "Marco",
  devices: [
    { name: "marco-laptop", fingerprint: "SHA256:Pq6s Jd0w 3nLx Bv7r" },
    { name: "marco-desktop", fingerprint: "SHA256:Lk2P 0vNa 8sGe qW5c" },
  ],
  recovery: "SHA256:Rc9x",
};

it("approve_card_and_confirm_show_every_device_and_send_the_digest", async () => {
  const user = userEvent.setup();
  vi.mocked(commands.listInvites).mockResolvedValue([
    {
      id: "i1",
      vault_id: "t1",
      rules: [
        { area: "prod/", level: "viewer" },
        { area: "staging/", level: "editor" },
      ],
      created: 0,
      expires: 0,
      state: "pending",
      requests: [],
    },
  ]);
  const closePanel = vi.fn();
  render(
    <>
      <JoinHost />
      <Panel right={0} anchor={{ current: null }} onClose={closePanel} />
    </>,
  );
  act(() => onJoin({ type: "Request", vault_id: "t1", vault_name: "Platform team", invite_id: "i1", request: REQ }));
  const ask = await screen.findByRole("region", { name: "Needs an answer" });
  expect(ask).toHaveTextContent("Marco wants to join Platform team");
  expect(ask).toHaveTextContent("marco-laptop · Pq6s…Bv7r");
  expect(within(ask).getByRole("button", { name: "Decline" })).toBeInTheDocument();
  await user.click(within(ask).getByRole("button", { name: "Approve…" }));
  const d = await screen.findByRole("dialog", { name: "Add Marco to Platform team?" });
  expect(closePanel).toHaveBeenCalled(); // the confirm is on top, not under the panel
  for (const t of ["marco-laptop", "SHA256:Pq6s Jd0w 3nLx Bv7r", "marco-desktop", "SHA256:Lk2P 0vNa 8sGe qW5c"])
    expect(d).toHaveTextContent(t);
  expect(d).toHaveTextContent("Recovery keySHA256:Rc9x");
  // Not received nearby: no Request row.
  expect(d).not.toHaveTextContent("Received over your network");
  await waitFor(() => expect(d).toHaveTextContent("prod/Viewer"));
  expect(d).toHaveTextContent("staging/Editor");
  await within(d).findByText(/Saving re-encrypts 46 secrets so Marco's devices can read them/);
  expect(commands.previewAccess).toHaveBeenCalledWith("t1", null, "member", [
    { area: "prod/", level: "viewer" },
    { area: "staging/", level: "editor" },
  ]);
  expect(commands.approveJoin).not.toHaveBeenCalled();
  await user.click(within(d).getByRole("button", { name: "Approve Marco" }));
  expect(commands.approveJoin).toHaveBeenCalledWith("t1", "i1", "r1", "d1", true);
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /Add Marco/ })).toBeNull());
  expect(useNotices.getState().items).toHaveLength(0);
});

it("withdrawn_request_drops_its_card_and_confirm_and_decline_revokes", async () => {
  const user = userEvent.setup();
  render(
    <>
      <JoinHost />
      <Panel right={0} anchor={{ current: null }} onClose={vi.fn()} />
    </>,
  );
  const req = { type: "Request", vault_id: "t1", vault_name: "Platform team", invite_id: "i1", request: REQ } as const;
  act(() => onJoin(req));
  await user.click(await screen.findByRole("button", { name: "Approve…" }));
  await screen.findByRole("dialog", { name: "Add Marco to Platform team?" });
  act(() => onJoin({ type: "Withdrawn", vault_id: "t1", invite_id: "i1", request_id: "r1" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /Add Marco/ })).toBeNull());
  expect(useNotices.getState().items).toHaveLength(0);
  // Decline asks, then revokes the invite.
  act(() => onJoin(req));
  await user.click(await screen.findByRole("button", { name: "Decline" }));
  const d = await screen.findByRole("dialog", { name: "Decline Marco's request?" });
  expect(commands.revokeInvite).not.toHaveBeenCalled();
  await user.click(within(d).getByRole("button", { name: "Decline Marco" }));
  expect(commands.revokeInvite).toHaveBeenCalledWith("i1");
  await waitFor(() => expect(useNotices.getState().items).toHaveLength(0));
});

it("pending_requests_are_seeded_from_invites_once_unlocked", async () => {
  useHosts.setState({ vaults: [team({ role: "admin", joining: null, read_only: false })] });
  vi.mocked(commands.listInvites).mockResolvedValue([
    { id: "i1", vault_id: "t1", rules: [], created: 0, expires: 0, state: "pending", requests: [REQ] },
  ]);
  render(<JoinHost />);
  await waitFor(() => expect(useNotices.getState().items[0]?.title).toBe("Marco wants to join Platform team"));
});

it("join_cards_leave_on_lock_and_a_reraised_request_shows_its_new_bundle", () => {
  const { unmount } = render(<JoinHost />);
  const req = { type: "Request", vault_id: "t1", vault_name: "Platform team", invite_id: "i1", request: REQ } as const;
  act(() => onJoin(req));
  // The same ref raised again with another bundle: the card (and what Approve sends) is the new one.
  act(() =>
    onJoin({ ...req, request: { ...REQ, digest: "d2", devices: [{ name: "eve-pc", fingerprint: "SHA256:Ev3" }] } }),
  );
  const items = useNotices.getState().items;
  expect(items).toHaveLength(1);
  expect(items[0]?.source).toContain("eve-pc");
  unmount();
  expect(useNotices.getState().items).toHaveLength(0);
});

it("a_second_join_link_while_join_is_open_takes_the_new_text", () => {
  useUi.setState({ editor: null });
  openJoin({ text: TEXT });
  const seq = useUi.getState().editorSeq;
  openJoin({ text: `${TEXT}2` });
  expect(useUi.getState().editor).toEqual({ kind: "join" });
  expect(useUi.getState().editorSeq).toBeGreaterThan(seq);
  render(<JoinVault onClose={vi.fn()} />);
  expect(screen.getByRole("textbox", { name: "Invite" })).toHaveValue(`${TEXT}2`);
});

it("invite_text_from_a_link_is_dropped_on_lock_and_when_the_discard_prompt_keeps_editing", async () => {
  // Locked before the flyover took it: the host unmounts and the text goes.
  openJoin({ text: TEXT });
  const { unmount } = render(<JoinHost />);
  unmount();
  useUi.setState({ editor: null });
  openJoin();
  const { unmount: un2 } = render(<JoinVault onClose={vi.fn()} />);
  expect(screen.getByRole("textbox", { name: "Invite" })).toHaveValue("");
  un2();
  // Another editor has unsaved changes: the discard prompt asks; Keep editing drops the text.
  useUi.setState({ editor: { kind: "identity", id: null }, editorDirty: "New identity", discardAsk: null });
  openJoin({ text: TEXT });
  expect(useUi.getState().discardAsk).toEqual({ next: { kind: "join" } });
  render(<EditorFlyover />);
  await userEvent.click(await screen.findByRole("button", { name: "Keep editing" }));
  expect(peekJoinPrefill()).toBeNull();
});

it("a request received over the network says so on its confirm, and nothing else changes", async () => {
  const user = userEvent.setup();
  vi.spyOn(receivedNearby, "has").mockImplementation((id) => id === "r1");
  render(
    <>
      <JoinHost />
      <Panel right={0} anchor={{ current: null }} onClose={vi.fn()} />
    </>,
  );
  act(() => onJoin({ type: "Request", vault_id: "t1", vault_name: "Platform team", invite_id: "i1", request: REQ }));
  await user.click(await screen.findByRole("button", { name: "Approve…" }));
  const d = await screen.findByRole("dialog", { name: "Add Marco to Platform team?" });
  expect(d).toHaveTextContent("RequestReceived over your network");
  await user.click(within(d).getByRole("button", { name: "Approve Marco" }));
  expect(commands.approveJoin).toHaveBeenCalledWith("t1", "i1", "r1", "d1", true);
  vi.restoreAllMocks();
});
