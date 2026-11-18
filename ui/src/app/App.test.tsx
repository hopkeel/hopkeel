import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const appStatus = vi.fn(),
  setup = vi.fn();
vi.mock("../bindings", () => ({
  commands: { appStatus: () => appStatus(), setup: (p: string, d: string) => setup(p, d) },
}));
vi.mock("../features/prompts/PromptHost", () => ({ PromptHost: () => null }));
vi.mock("../features/hosts/HostsTab", () => ({ HostsTab: () => <div>hosts-stub</div> }));
vi.mock("../features/hosts/Keychain", () => ({ Keychain: () => null }));
vi.mock("../features/terminal/TerminalView", () => ({ TerminalView: () => null }));
import { App } from "./App";

beforeEach(() => {
  appStatus.mockReset();
  setup.mockReset();
});

it("clears the recovery key from the DOM after continue", async () => {
  appStatus.mockResolvedValue("Setup");
  setup.mockResolvedValue("SECRET-KEY-TEXT");
  render(<App />);
  await userEvent.type(await screen.findByLabelText("Passphrase"), "a-long-enough-pass");
  await userEvent.type(screen.getByLabelText("Confirm passphrase"), "a-long-enough-pass");
  await userEvent.click(screen.getByRole("button", { name: /create/i }));
  expect(await screen.findByText("SECRET-KEY-TEXT")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("checkbox", { name: /stored it/i }));
  await userEvent.click(screen.getByRole("button", { name: /continue/i }));
  expect(await screen.findByText("hosts-stub")).toBeInTheDocument();
  expect(screen.queryByText("SECRET-KEY-TEXT")).toBeNull();
});

it("shows an error with Retry when appStatus fails", async () => {
  appStatus.mockRejectedValueOnce(new Error("boom")).mockResolvedValueOnce("Locked");
  render(<App />);
  await userEvent.click(await screen.findByRole("button", { name: "Retry" }));
  // The window is undecorated, so the gate screens carry the frame too.
  expect(screen.getByRole("img", { name: "Hopline" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Close window" })).toBeInTheDocument();
  expect(await screen.findByRole("button", { name: /unlock/i })).toBeInTheDocument();
});
