// Owner R2 E: Ready to send. One row per waiting change in plain words, View diff / Discard / Send each, and Send all.
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const A = "a".repeat(40);
const B = "b".repeat(40);
vi.mock("../../bindings", () => ({
  commands: {
    readyToSend: vi.fn(),
    sendChanges: vi.fn(async () => ({ type: "UpToDate" })),
    discardWaiting: vi.fn(async () => null),
    changeDiff: vi.fn(async () => ({
      change: { id: "x", short: "aaaaaaa", kind: "change", who: null, time: 0 },
      parents: [{ short: "1234567", trusted: true }],
      files: [{ host: "deploy", path: "keys/deploy.toml", security: false, rows: [], file_diff: "+label = deploy" }],
    })),
    listVaults: vi.fn(async () => []),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
  },
}));
import { commands, type SyncStateDto } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { openSendSheet, ReadyToSend, useSendSheet } from "./ReadyToSend";

const rows = [
  { id: A, text: "You added key deploy", detail: null },
  { id: B, text: "You changed host db", detail: "port 22 → 2222" },
];

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(commands.readyToSend).mockResolvedValue(rows);
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [{ id: "t1", name: "Platform team", role: "admin" }] as never,
  });
  useSendSheet.setState({ open: null });
});

it("lists_each_waiting_change_and_sends_one_or_all", async () => {
  render(<ReadyToSend />);
  openSendSheet("t1");
  const sheet = await screen.findByRole("dialog", { name: "Ready to send" });
  expect(within(sheet).getByText("In Platform team")).toBeInTheDocument();
  expect(within(sheet).getByText("Nothing leaves this device until you send it.")).toBeInTheDocument();
  const items = await within(sheet).findAllByRole("listitem");
  expect(items.map((i) => i.querySelector(".rs-text")?.textContent)).toEqual([
    "You added key deploy",
    "You changed host db",
  ]);
  expect(within(items[1] as HTMLElement).getByText("port 22 → 2222")).toBeInTheDocument();
  // A later row's Send takes the ones above it too: its name says so.
  expect(
    within(items[1] as HTMLElement).getByRole("button", { name: "Send You changed host db and 1 change above it" }),
  ).toBeInTheDocument();
  await userEvent.click(within(items[0] as HTMLElement).getByRole("button", { name: "Send You added key deploy" }));
  expect(commands.sendChanges).toHaveBeenCalledWith("t1", A);
  await userEvent.click(within(sheet).getByRole("button", { name: "Send all 2" }));
  await waitFor(() => expect(commands.sendChanges).toHaveBeenLastCalledWith("t1", B));
});

it("row_buttons_wait_while_a_send_runs", async () => {
  let done: (v: SyncStateDto) => void = () => {};
  vi.mocked(commands.sendChanges).mockImplementationOnce(() => new Promise((r) => (done = r)));
  render(<ReadyToSend />);
  openSendSheet("t1");
  const sheet = await screen.findByRole("dialog", { name: "Ready to send" });
  const items = await within(sheet).findAllByRole("listitem");
  await userEvent.click(within(items[0] as HTMLElement).getByRole("button", { name: "Send You added key deploy" }));
  for (const b of within(items[1] as HTMLElement).getAllByRole("button", { name: /^(Send|Discard) / }))
    expect(b).toBeDisabled();
  expect(within(items[0] as HTMLElement).getByRole("button", { name: "Discard You added key deploy" })).toBeDisabled();
  done({ type: "UpToDate" });
  await waitFor(() =>
    expect(within(items[0] as HTMLElement).getByRole("button", { name: "Discard You added key deploy" })).toBeEnabled(),
  );
});

it("a_send_while_review_waits_is_announced_and_said_in_the_sheet", async () => {
  vi.mocked(commands.sendChanges).mockResolvedValueOnce({ type: "WaitingForReview", unverified: 1 });
  render(<ReadyToSend />);
  openSendSheet("t1");
  const sheet = await screen.findByRole("dialog", { name: "Ready to send" });
  const status = within(sheet).getByTestId("send-status");
  expect(status).toHaveAttribute("role", "status");
  expect(status).toBeEmptyDOMElement();
  const [first] = await within(sheet).findAllByRole("listitem");
  await userEvent.click(within(first as HTMLElement).getByRole("button", { name: "Send You added key deploy" }));
  await waitFor(() => expect(status).toHaveTextContent("Sent. It goes out once the review in Changes clears."));
});

it("view_diff_shows_the_change_and_discard_asks_first", async () => {
  render(<ReadyToSend />);
  openSendSheet("t1");
  const sheet = await screen.findByRole("dialog", { name: "Ready to send" });
  const [first] = await within(sheet).findAllByRole("listitem");
  await userEvent.click(within(first as HTMLElement).getByRole("button", { name: "View diff You added key deploy" }));
  expect(commands.changeDiff).toHaveBeenCalledWith("t1", A);
  expect(await within(sheet).findByText("keys/deploy.toml")).toBeInTheDocument();
  await userEvent.click(within(first as HTMLElement).getByRole("button", { name: "Discard You added key deploy" }));
  const ask = await screen.findByRole("dialog", { name: "Discard 2 changes on this computer?" });
  await userEvent.click(within(ask).getByRole("button", { name: "Discard" }));
  expect(commands.discardWaiting).toHaveBeenCalledWith("t1", A);
});
