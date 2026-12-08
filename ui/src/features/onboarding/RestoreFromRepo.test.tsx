import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const restore = vi.fn();
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("../../bindings", () => ({
  VAULT_EVENT: "vault-progress",
  commands: { restoreFromRepository: (...a: unknown[]) => restore(...a) },
}));
import { RestoreFromRepo } from "./RestoreFromRepo";

const URL = "git@git.example.com:you/hopkeel-personal.git";
const DONE = {
  type: "Restored",
  data: {
    device: "home-pc",
    unopened: [{ label: "db-backup", kind: "password" }],
    teams: [{ name: "Platform", server: "git.example.com", added: true, approvers: ["Marco"], note: null }],
    replaced: true,
  },
};

beforeEach(() => restore.mockReset());

async function toKey(onPair = () => {}, onRestored = () => {}) {
  render(<RestoreFromRepo onRestored={onRestored} onPair={onPair} onBack={() => {}} />);
  await userEvent.type(screen.getByLabelText("Repository address"), URL);
  await userEvent.click(screen.getByRole("button", { name: "Next" }));
  await userEvent.type(screen.getByLabelText("Recovery key"), "RK-TEXT");
  await userEvent.type(screen.getByLabelText("Name this device"), "home-pc");
  await userEvent.type(screen.getByLabelText("Passphrase for this computer"), "a-long-enough-pass");
  expect(screen.getByText(/Your old devices are cut off from this vault/)).toHaveTextContent("home-pc");
  await userEvent.click(screen.getByRole("button", { name: "Restore" }));
}

it("with no recent device it goes straight to the restore, and names what didn't open", async () => {
  restore.mockResolvedValue(DONE);
  const onRestored = vi.fn();
  await toKey(undefined, onRestored);
  expect(await screen.findByRole("heading", { name: "Your personal vault is back on home-pc" })).toBeInTheDocument();
  expect(restore).toHaveBeenCalledWith(
    "a-long-enough-pass",
    "home-pc",
    "RK-TEXT",
    { url: URL, auth: { type: "Agent" }, ca_pem: null, token: null },
    false,
  );
  expect(screen.getByText("Added. Read-only until Marco approves home-pc.")).toBeInTheDocument();
  expect(screen.getByRole("alert")).toHaveTextContent(
    "db-backup password, in Personal, didn't open with the recovery key.",
  );
  await userEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(onRestored).toHaveBeenCalled();
});

it("a device that synced recently is offered for pairing first", async () => {
  restore.mockResolvedValue({ type: "OtherDevices", data: [{ name: "work-laptop", last_change: 0 }] });
  const onPair = vi.fn();
  await toKey(onPair);
  expect(await screen.findByText(/work-laptop synced/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "I already use Hopkeel" }));
  expect(onPair).toHaveBeenCalled();
  expect(restore).toHaveBeenCalledTimes(1);
});

it("replacing the history needs the typed confirmation, then restores with replace", async () => {
  restore.mockResolvedValueOnce({ type: "OtherDevices", data: [{ name: "work-laptop", last_change: 0 }] });
  restore.mockResolvedValueOnce(DONE);
  await toKey();
  const go = await screen.findByRole("button", { name: "None of them works" });
  expect(go).toBeDisabled();
  await userEvent.type(screen.getByRole("textbox"), "Personal");
  await userEvent.click(go);
  expect(await screen.findByRole("heading", { name: /is back on home-pc/ })).toBeInTheDocument();
  expect(restore).toHaveBeenLastCalledWith("a-long-enough-pass", "home-pc", "RK-TEXT", expect.anything(), true);
});

it("a wrong recovery key stays on the key step and says so", async () => {
  restore.mockImplementationOnce(async () => {
    throw { kind: "WrongRecoveryKey", message: "x", details: null };
  });
  await toKey();
  expect(await screen.findByRole("alert")).toHaveTextContent("That recovery key doesn't open this vault.");
  expect(screen.getByLabelText("Recovery key")).toHaveValue("RK-TEXT");
  expect(restore).toHaveBeenCalledTimes(1);
});
