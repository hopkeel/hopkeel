import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));

vi.mock("../../bindings", () => ({
  commands: {
    setPersonalRemote: vi.fn(async () => null),
    vaultOverview: vi.fn(async () => ({ hosts: 6, secrets: 4 })),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
  },
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { AddRemote } from "./AddRemote";
import { vaultSummary } from "../../test/fixtures";

const PERSONAL = vaultSummary({ id: "p", name: "Personal", remote: null, role: "owner", state: { type: "LocalOnly" } });
const URL = "git@git.example.com:you/hopkeel-personal.git";

beforeEach(() => {
  vi.clearAllMocks();
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [PERSONAL],
    identities: [],
  });
});

it("add_remote_flyover_matches_board", async () => {
  render(<AddRemote onClose={() => {}} />);
  expect(screen.getByRole("heading", { level: 2, name: "Back up to a repository" })).toBeInTheDocument();
  expect(screen.getByText("Personal vault")).toBeInTheDocument();
  expect(
    screen.getByText(
      "Send your personal vault to a private, empty repository so your other devices can sync it. Only your devices and your recovery key can decrypt its secrets.",
    ),
  ).toBeInTheDocument();
  expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual([
    "Repository",
    "Sign in to the repository",
    "First send",
  ]);
  expect(screen.getByText("ssh or https. The address must be empty.")).toBeInTheDocument();
  // Real counts from the personal vault.
  expect(
    await screen.findByText("6 hosts and 4 sealed secrets. This device signs every change from now on."),
  ).toBeInTheDocument();
  expect(commands.vaultOverview).toHaveBeenCalledWith("p");
  expect(
    screen.getByText(
      "Host names, addresses and folders are stored as plain text so changes can be reviewed; secrets are encrypted. Keep the address private.",
    ),
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Cancel" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Connect and send" })).toBeDisabled();
  await userEvent.type(screen.getByLabelText("Repository address"), URL);
  expect(screen.getByText("SSH")).toBeInTheDocument();
  expect(
    screen
      .getAllByRole("radio")
      .filter((r) => r.closest("[aria-label='Sign in with']"))
      .map((r) => r.textContent),
  ).toEqual(["SSH agent", "Identity from the Keychain"]);
  expect(screen.getByRole("button", { name: "Connect and send" })).toBeEnabled();
});

it("counts_take_the_singular", async () => {
  vi.mocked(commands.vaultOverview).mockResolvedValueOnce({
    hosts: 1,
    secrets: 1,
  } as never);
  render(<AddRemote onClose={() => {}} />);
  expect(await screen.findByText(/^1 host and 1 sealed secret\./)).toBeInTheDocument();
});

it("a_refused_non_empty_repo_keeps_the_fields_and_offers_try_again", async () => {
  vi.mocked(commands.setPersonalRemote).mockRejectedValueOnce({
    kind: "NotEmpty",
    message: "That address must be empty",
    details: null,
  });
  const onClose = vi.fn();
  render(<AddRemote onClose={onClose} />);
  await userEvent.type(screen.getByLabelText("Repository address"), URL);
  await userEvent.click(screen.getByRole("button", { name: "Connect and send" }));
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent(
    "Couldn't connect the repository: it isn't empty. Use an empty one for your personal vault.",
  );
  expect(toastTexts()).toEqual(["Couldn't save the repository: That address must be empty"]);
  expect(screen.getByLabelText("Repository address")).toHaveValue(URL);
  expect(onClose).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Try again" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(toastTexts()).toContain("Saved the repository");
  expect(commands.setPersonalRemote).toHaveBeenLastCalledWith({
    url: URL,
    auth: { type: "Agent" },
    ca_pem: null,
    token: null,
  });
});

it("a_recovered_device_is_told_why_and_not_offered_try_again", async () => {
  const text =
    "This device was recovered and isn't listed as one of your devices yet, so your vault can't be sent. Approve it from another of your devices (coming in a later update).";
  vi.mocked(commands.setPersonalRemote).mockRejectedValueOnce({
    kind: "NeedsReEnrolment",
    message: text,
    details: null,
  });
  render(<AddRemote onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Repository address"), URL);
  await userEvent.click(screen.getByRole("button", { name: "Connect and send" }));
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent(`Couldn't connect the repository. ${text}`);
  expect(alert).not.toHaveTextContent("Check the sync address");
  expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
  expect(screen.getByRole("button", { name: "Connect and send" })).toBeDisabled();
});

it("an_unreachable_server_or_a_moved_repository_shows_its_own_text", async () => {
  render(<AddRemote onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Repository address"), URL);
  for (const [kind, message] of [
    ["Offline", "Couldn't reach the server. Nothing was sent."],
    ["RemoteAhead", "The repository changed while setting up. Nothing was pushed \u2014 try again."],
  ]) {
    vi.mocked(commands.setPersonalRemote).mockRejectedValueOnce({ kind, message, details: null });
    await userEvent.click(screen.getByRole("button", { name: /Connect and send|Try again/ }));
    const alert = await screen.findByRole("alert");
    await waitFor(() => expect(alert).toHaveTextContent(`Couldn't connect the repository. ${message}`));
    expect(alert).not.toHaveTextContent("Check the sync address");
    expect(screen.getByRole("button", { name: "Try again" })).toBeEnabled();
  }
});

it("the_sign_in_choice_takes_the_arrow_keys", async () => {
  render(<AddRemote onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Repository address"), URL);
  const group = screen.getByRole("radiogroup", { name: "Sign in with" });
  within(group).getByRole("radio", { name: "SSH agent" }).focus();
  await userEvent.keyboard("{ArrowDown}");
  expect(within(group).getByRole("radio", { name: "Identity from the Keychain" })).toBeChecked();
  expect(within(group).getByRole("radio", { name: "Identity from the Keychain" })).toHaveFocus();
});
