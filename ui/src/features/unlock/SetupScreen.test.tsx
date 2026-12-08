import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const setup = vi.fn();
const link = vi.fn(async (): Promise<unknown> => null);
vi.mock("../../bindings", () => ({
  LINK_EVENT: "deep-link",
  commands: {
    // Nearby off (its default): the screens call nothing that opens a socket.
    getNearbySetting: vi.fn(async () => false),
    setup: (p: string, d: string) => setup(p, d),
    pendingDeepLink: () => link(),
    lastReset: async () => null,
    cancelPairing: async () => null,
  },
}));
import { SetupScreen } from "./SetupScreen";

beforeEach(() => setup.mockReset());

const pick = (name: RegExp) => userEvent.click(screen.getByRole("button", { name }));
const NEW = /I'm new to Hopkeel/;

async function fill(a: string, b: string) {
  await pick(NEW);
  await userEvent.type(screen.getByLabelText("Passphrase"), a);
  await userEvent.type(screen.getByLabelText("Confirm passphrase"), b);
  await userEvent.click(screen.getByRole("button", { name: /create/i }));
}

it("SetupScreen rejects mismatched or short passphrases", async () => {
  const { unmount } = render(<SetupScreen onDone={() => {}} onPaired={() => {}} />);
  await fill("short", "short");
  expect(await screen.findByRole("alert")).toHaveTextContent(/12/);
  unmount();
  render(<SetupScreen onDone={() => {}} onPaired={() => {}} />);
  await fill("a-long-enough-pass", "a-long-enough-different");
  expect(await screen.findByRole("alert")).toHaveTextContent(/match/i);
  expect(setup).not.toHaveBeenCalled();
});

it("SetupScreen passes the recovery key up on success", async () => {
  setup.mockResolvedValue("KEY-TEXT");
  const onDone = vi.fn();
  render(<SetupScreen onDone={onDone} onPaired={() => {}} />);
  await fill("a-long-enough-pass", "a-long-enough-pass");
  await vi.waitFor(() => expect(onDone).toHaveBeenCalledWith("KEY-TEXT"));
});

it("counts the passphrase in characters, as the backend does", async () => {
  render(<SetupScreen onDone={() => {}} onPaired={() => {}} />);
  const six = "😀".repeat(6); // 12 UTF-16 units, 6 characters
  await pick(NEW);
  await userEvent.type(screen.getByLabelText("Passphrase"), six);
  await userEvent.type(screen.getByLabelText("Confirm passphrase"), six);
  await userEvent.click(screen.getByRole("button", { name: "Create vault" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(/at least 12/);
  expect(setup).not.toHaveBeenCalled();
});

it("a pair link opens Pair this device prefilled, behind the start screen, and starts nothing", async () => {
  link.mockResolvedValueOnce({ type: "Pair", url: "git@git.example.com:you/hopkeel-personal.git", ca: null });
  render(<SetupScreen onDone={() => {}} onPaired={() => {}} />);
  expect(await screen.findByRole("heading", { name: "Pair this device" })).toBeInTheDocument();
  expect(screen.getByLabelText("Personal vault repository address")).toHaveValue(
    "git@git.example.com:you/hopkeel-personal.git",
  );
  expect(setup).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Back" }));
  expect(screen.getByRole("heading", { name: "Welcome to Hopkeel" })).toBeInTheDocument();
});

it("the start screen offers three ways in, and I already use Hopkeel pairs", async () => {
  render(<SetupScreen onDone={() => {}} onPaired={() => {}} />);
  expect(screen.getByRole("button", { name: NEW })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /Restore from my repository/ })).toBeInTheDocument();
  await pick(/I already use Hopkeel/);
  expect(screen.getByRole("heading", { name: "Pair this device" })).toBeInTheDocument();
  // Before setup there is no Keychain: an ssh remote signs in with the agent only.
  expect(screen.queryByRole("radio", { name: "Identity from the Keychain" })).toBeNull();
});
