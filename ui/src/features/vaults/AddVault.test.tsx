import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { AddTeamVaultDto, FirstUseDto, VaultSummaryDto } from "../../bindings";

const handlers = vi.hoisted(() => [] as ((e: { payload: unknown }) => void)[]);
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_n: string, f: (e: { payload: unknown }) => void) => {
    handlers.push(f);
    return () => {};
  },
}));

vi.mock("../../bindings", () => ({
  VAULT_EVENT: "vault-progress",
  VAULT_SETUP_STEPS: 7,
  commands: {
    addTeamVault: vi.fn(),
    createTeamVault: vi.fn(),
    // Unreadable by default: the plain NotEmpty refusal.
    foundTeamVault: vi.fn(async () => {
      throw { kind: "Network", message: "unreachable", details: null };
    }),
    trustFirstUse: vi.fn(async () => ({ id: "t1" })),
    cancelVaultSetup: vi.fn(async () => null),
    listedTeamVaults: vi.fn(async () => []),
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
import { AddVault } from "./AddVault";

const FIRST: FirstUseDto = {
  vault_id: "t1",
  name: "Platform team",
  steps: [
    { label: "Connected to git.example.com", detail: null, state: "Done" },
    { label: "Downloaded the vault", detail: null, state: "Done" },
    { label: "Found you in the member list", detail: null, state: "Done" },
    { label: "Trust the vault's admins", detail: null, state: "Current" },
    { label: "Check the commits against the trusted list", detail: null, state: "Pending" },
    { label: "Unlock the hosts you can read", detail: null, state: "Pending" },
    { label: "Finish", detail: null, state: "Pending" },
  ],
  admins: [
    { name: "Priya", device: "laptop-2", fingerprint: "SHA256:4dQk", signed_anchor: true },
    { name: "Priya", device: "desktop", fingerprint: "SHA256:Hc81", signed_anchor: false },
  ],
  me: { name: "You", role: "admin" },
  commits: 212,
  hosts: 14,
  secrets: 42,
  recorded: { type: "Unrecorded" },
};
const ASK = { type: "Trust" as const, data: FIRST };

beforeEach(() => {
  vi.clearAllMocks();
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [],
    navVault: null,
    identities: [{ id: "i1", vault_id: "p", label: "git-deploy", username: "git", auth_type: "key" }],
  });
});

const url = () => screen.getByLabelText("Repository address");

it("adding_or_creating_a_vault_names_no_storage_engine_words", () => {
  const words = /\b(commit\w*|push\w*|pull\w*|branch\w*|git server)\b/i; // "repository" is the server's one name (owner, F12)
  for (const mode of ["clone", "create"] as const) {
    const r = render(<AddVault mode={mode} onClose={() => {}} />);
    expect(document.body.textContent).not.toMatch(words);
    r.unmount();
  }
});

it("add_vault_scheme_picks_signin_choices", async () => {
  render(<AddVault mode="clone" onClose={() => {}} />);
  await userEvent.type(url(), "git@git.example.com:platform/v.git");
  expect(screen.getByRole("radio", { name: "SSH agent" })).toBeChecked();
  expect(screen.getByRole("radio", { name: "Identity from the Keychain" })).toBeInTheDocument();
  expect(screen.queryByRole("radio", { name: "Sealed token" })).toBeNull();
  await userEvent.clear(url());
  await userEvent.type(url(), "https://git.example.com/platform/v.git");
  expect(screen.getByRole("radio", { name: "Git credential helper" })).toBeChecked();
  await userEvent.click(screen.getByRole("radio", { name: "Sealed token" }));
  // The token is masked, can be unsealed locally, and the URL-user help shows.
  const tok = screen.getByLabelText("Access token");
  expect(tok).toHaveAttribute("type", "password");
  await userEvent.type(tok, "s3cret");
  await userEvent.click(screen.getByRole("button", { name: "Unseal access token" }));
  expect(tok).toHaveAttribute("type", "text");
  expect(screen.getByText(/Include your user name in the URL \(https:\/\/you@host\/…\)/)).toBeInTheDocument();
});

/** Owner ruling S(c): a vault the personal vault lists with a token named for every device types none. */
it("a_listed_vault_with_a_named_token_asks_for_none", async () => {
  vi.mocked(commands.listedTeamVaults).mockResolvedValue([
    {
      id: "t9",
      name: "Platform team",
      url: "https://git.example.com/platform/v.git",
      auth_kind: "token",
      ca_pem: null,
      token_named: true,
    },
  ]);
  vi.mocked(commands.addTeamVault).mockReturnValue(new Promise(() => {}));
  render(<AddVault mode="clone" onClose={() => {}} />);
  await userEvent.type(url(), "https://git.example.com/platform/v.git");
  await userEvent.click(screen.getByRole("radio", { name: "Sealed token" }));
  expect(screen.queryByLabelText("Access token")).toBeNull();
  expect(screen.getByText(/the one all your devices use\. Nothing to type\./)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Clone vault" }));
  expect(commands.addTeamVault).toHaveBeenCalledWith({
    url: "https://git.example.com/platform/v.git",
    auth: { type: "Token" },
    ca_pem: null,
    token: null,
  });
});

it("failure_keeps_fields_and_names_cause", async () => {
  vi.mocked(commands.addTeamVault).mockRejectedValueOnce({
    kind: "Auth",
    message: "sign-in refused",
    details: null,
  });
  render(<AddVault mode="clone" onClose={() => {}} />);
  await userEvent.type(url(), "https://git.example.com/p/v.git");
  await userEvent.click(screen.getByRole("radio", { name: "Sealed token" }));
  await userEvent.type(screen.getByLabelText("Access token"), "tok");
  await userEvent.click(screen.getByRole("button", { name: "Clone vault" }));
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent("Couldn't clone: sign-in refused");
  expect(alert).toHaveTextContent("Nothing was saved");
  expect(url()).toHaveValue("https://git.example.com/p/v.git");
  expect(screen.getByLabelText("Access token")).toHaveValue("tok");
  expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
  expect(vi.mocked(commands.addTeamVault).mock.lastCall![0]).toMatchObject({
    auth: { type: "Token" },
    token: "tok",
  });
});

it("first_sync_stepper_shows_admin_fingerprints_before_trust", async () => {
  vi.mocked(commands.addTeamVault).mockResolvedValueOnce(ASK);
  const onClose = vi.fn();
  render(<AddVault mode="clone" onClose={onClose} />);
  await userEvent.type(url(), "git@git.example.com:p/v.git");
  await userEvent.click(screen.getByRole("button", { name: "Clone vault" }));
  expect(await screen.findByText("step 4 of 7")).toBeInTheDocument();
  expect(screen.getByText("SHA256:4dQk")).toBeInTheDocument();
  expect(screen.getByText("SHA256:Hc81")).toBeInTheDocument();
  // The key that signed the first version is called out.
  expect(
    within(screen.getByText("SHA256:4dQk").closest("li")!).getByText("signed the first version"),
  ).toBeInTheDocument();
  expect(screen.queryAllByText("signed the first version")).toHaveLength(1);
  expect(commands.trustFirstUse).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Trust and finish" }));
  expect(commands.trustFirstUse).toHaveBeenCalledWith("t1");
  await waitFor(() => expect(onClose).toHaveBeenCalled());
});

it("cancel_setup_discards_the_clone", async () => {
  vi.mocked(commands.addTeamVault).mockResolvedValueOnce(ASK);
  const onClose = vi.fn();
  render(<AddVault mode="clone" onClose={onClose} />);
  await userEvent.type(url(), "git@git.example.com:p/v.git");
  await userEvent.click(screen.getByRole("button", { name: "Clone vault" }));
  await userEvent.click(await screen.findByRole("button", { name: "Cancel setup" }));
  expect(commands.cancelVaultSetup).toHaveBeenCalledWith("t1");
  expect(onClose).toHaveBeenCalled();
});

it("create_failure_keeps_fields_and_offers_clone_instead", async () => {
  vi.mocked(commands.createTeamVault).mockRejectedValueOnce({
    kind: "NotEmpty",
    message: "that address isn't empty: choose an empty one, or clone it instead",
    details: null,
  });
  render(<AddVault mode="create" onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Vault name"), "Platform team");
  await userEvent.type(url(), "git@git.example.com:p/v.git");
  await userEvent.click(screen.getByRole("button", { name: "Create vault" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Couldn't create: that address isn't empty.");
  expect(screen.getByText("This address already holds changes.")).toBeInTheDocument();
  expect(screen.getByLabelText("Vault name")).toHaveValue("Platform team");
  await userEvent.click(screen.getByRole("button", { name: "Clone it instead" }));
  expect(screen.getByRole("radio", { name: "Clone existing" })).toBeChecked();
  expect(url()).toHaveValue("git@git.example.com:p/v.git");
  expect(screen.queryByRole("alert")).toBeNull();
});

it("create at an address holding a team vault names it, the two ways in and who to ask (FirstRunVaultFound)", async () => {
  vi.mocked(commands.createTeamVault).mockRejectedValueOnce({
    kind: "NotEmpty",
    message: "that address isn't empty: choose an empty one, or clone it instead",
    details: null,
  });
  vi.mocked(commands.foundTeamVault).mockResolvedValueOnce({ name: "Platform team", admins: ["Priya", "Marco"] });
  render(<AddVault mode="create" onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Vault name"), "Mine");
  await userEvent.type(url(), "https://git.example.com/platform/hopkeel-vault.git");
  await userEvent.click(screen.getByRole("button", { name: "Create vault" }));
  const found = await screen.findByRole("alert");
  expect(found).toHaveTextContent("This address already holds a team vault: Platform team");
  expect(found).toHaveTextContent("Platform team comes across with your other vaults.");
  expect(found).toHaveTextContent("Ask an admin of Platform team (Priya or Marco) for an invite.");
  expect(within(found).getByRole("button", { name: "Use invite code" })).toBeInTheDocument();
  // Pairing would replace this computer's setup: it says so first.
  await userEvent.click(within(found).getByRole("button", { name: "Pair this computer" }));
  expect(await screen.findByRole("dialog", { name: "Pair this computer" })).toHaveTextContent(
    "Pairing replaces this computer's setup",
  );
});

it("progress_events_show_step_n_of_7_while_cloning", async () => {
  vi.mocked(commands.addTeamVault).mockReturnValueOnce(new Promise(() => {}));
  render(<AddVault mode="clone" onClose={() => {}} />);
  await userEvent.type(url(), "git@git.example.com:p/v.git");
  await userEvent.click(screen.getByRole("button", { name: "Clone vault" }));
  await waitFor(() => expect(handlers.length).toBeGreaterThan(0));
  act(() =>
    handlers.forEach((h) =>
      h({ payload: { url: "git@git.example.com:p/v.git", step: 3, label: "Downloading the vault" } }),
    ),
  );
  expect(await screen.findByRole("status")).toHaveTextContent("step 3 of 7 · Downloading the vault");
  // A stray payload is ignored (TS-10).
  act(() => handlers.forEach((h) => h({ payload: { nonsense: true } })));
  expect(screen.getByRole("status")).toHaveTextContent("step 3 of 7");
});

it("closing the flyover during the clone clears the nav's Setting up row, also when the clone lands later", async () => {
  const { useVaultTab } = await import("./store");
  let land: (d: AddTeamVaultDto) => void = () => {};
  vi.mocked(commands.addTeamVault).mockReturnValueOnce(new Promise<AddTeamVaultDto>((r) => (land = r)));
  const { unmount } = render(<AddVault mode="clone" onClose={() => {}} />);
  await userEvent.type(url(), "git@git.example.com:p/v.git");
  await userEvent.click(screen.getByRole("button", { name: "Clone vault" }));
  expect(useVaultTab.getState().setup).not.toBeNull();
  unmount();
  expect(useVaultTab.getState().setup).toBeNull();
  await act(async () => land(ASK));
  expect(commands.cancelVaultSetup).toHaveBeenCalledWith("t1");
  expect(useVaultTab.getState().setup).toBeNull();
});

it("the flyover subtitle names the mode, then the repository at first sync", async () => {
  vi.mocked(commands.addTeamVault).mockResolvedValueOnce(ASK);
  render(<AddVault mode="clone" onClose={() => {}} />);
  expect(screen.getByText("clone from a URL")).toBeInTheDocument();
  await userEvent.type(url(), "git@git.example.com:platform/hopkeel-vault.git");
  await userEvent.click(screen.getByRole("button", { name: "Clone vault" }));
  expect(await screen.findByText("git.example.com:platform/hopkeel-vault")).toBeInTheDocument();
});

it("setup_says_who_can_see_what", () => {
  for (const mode of ["clone", "create"] as const) {
    const r = render(<AddVault mode={mode} onClose={() => {}} />);
    const who = screen.getByRole("region", { name: "Who can see what" });
    expect(who).toHaveTextContent(
      "Every member can see and change everything in this vault. Anyone with access to the repository can see host names, addresses, usernames and who is on the team; passwords, keys and one-time code secrets stay encrypted to members' devices. If someone leaves, they keep what they could read until then, so Hopkeel lists those credentials to change.",
    );
    r.unmount();
  }
});

it("the_clone_or_create_choice_takes_the_arrow_keys", async () => {
  render(<AddVault mode="clone" onClose={() => {}} />);
  const clone = screen.getByRole("radio", { name: "Clone existing" });
  expect(screen.getByRole("radio", { name: "Create new" })).toHaveAttribute("tabindex", "-1");
  clone.focus();
  await userEvent.keyboard("{ArrowRight}");
  expect(screen.getByRole("radio", { name: "Create new" })).toBeChecked();
  expect(screen.getByRole("radio", { name: "Create new" })).toHaveFocus();
  await userEvent.keyboard("{Home}");
  expect(clone).toBeChecked();
});

it("a_vault_whose_admins_match_the_record_is_added_without_the_trust_prompt", async () => {
  const line = "Added because its admins are the same as when it was added on work-laptop.";
  vi.mocked(commands.addTeamVault).mockResolvedValueOnce({
    type: "Added",
    data: {
      // as: the flyover reads nothing of the added vault
      vault: { id: "t1" } as VaultSummaryDto,
      steps: {
        ...FIRST,
        recorded: { type: "Same", added_on: "work-laptop" },
        steps: FIRST.steps.map((s) => ({
          ...s,
          state: "Done" as const,
          detail: s.state === "Current" ? line : s.detail,
        })),
      },
    },
  });
  const onClose = vi.fn();
  render(<AddVault mode="clone" onClose={onClose} />);
  await userEvent.type(url(), "git@git.example.com:p/v.git");
  await userEvent.click(screen.getByRole("button", { name: "Clone vault" }));
  // The steps ticked through, the trust step says why: no question and no button.
  const step = (await screen.findByText(line)).closest("li")!;
  expect(step).toHaveAttribute("data-state", "Done");
  expect(within(step).getByText("Trust the vault's admins")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Trust and finish" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Cancel setup" })).toBeNull();
  expect(screen.queryByText(/SHA256:/)).toBeNull();
  // It closes by itself.
  await waitFor(() => expect(onClose).toHaveBeenCalled(), { timeout: 3000 });
  expect(commands.trustFirstUse).not.toHaveBeenCalled();
  expect(commands.cancelVaultSetup).not.toHaveBeenCalled();
});

it("changed_admins_say_where_the_vault_was_added_and_mark_who_is_new", async () => {
  vi.mocked(commands.addTeamVault).mockResolvedValueOnce({
    type: "Trust",
    data: {
      ...FIRST,
      admins: [
        ...FIRST.admins,
        { name: "Sam", device: "sam-laptop", fingerprint: "SHA256:Vb2r", signed_anchor: false },
      ],
      recorded: { type: "Changed", added_on: "work-laptop", new_admins: ["SHA256:Vb2r"] },
    },
  });
  render(<AddVault mode="clone" onClose={() => {}} />);
  await userEvent.type(url(), "git@git.example.com:p/v.git");
  await userEvent.click(screen.getByRole("button", { name: "Clone vault" }));
  expect(
    await screen.findByText("This vault's admins have changed since it was added on work-laptop. Its admins now:"),
  ).toBeInTheDocument();
  expect(screen.getByText(/Compare Sam's fingerprint with Sam, in person or on a call\./)).toBeInTheDocument();
  // Sam's row is marked New; the others aren't.
  const sam = screen.getByText("SHA256:Vb2r").closest("li")!;
  expect(sam).toHaveAttribute("data-new", "true");
  expect(within(sam).getByText("New")).toBeInTheDocument();
  const priya = screen.getByText("SHA256:4dQk").closest("li")!;
  expect(priya).not.toHaveAttribute("data-new");
  expect(screen.getAllByText("New")).toHaveLength(1);
  expect(screen.getByRole("button", { name: "Trust and finish" })).toBeInTheDocument();
});

it("no_record_asks_as_before_without_the_changed_note", async () => {
  vi.mocked(commands.addTeamVault).mockResolvedValueOnce(ASK);
  render(<AddVault mode="clone" onClose={() => {}} />);
  await userEvent.type(url(), "git@git.example.com:p/v.git");
  await userEvent.click(screen.getByRole("button", { name: "Clone vault" }));
  expect(await screen.findByText("step 4 of 7")).toBeInTheDocument();
  expect(screen.queryByText(/have changed since/)).toBeNull();
  expect(screen.getByText(/Compare the fingerprints with their owners, in person or on a call\./)).toBeInTheDocument();
  expect(screen.queryByText("New")).toBeNull();
});
