import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const appStatus = vi.fn(),
  setup = vi.fn();
vi.mock("../bindings", () => ({
  MENU_SETTINGS_EVENT: "menu-settings",
  LINK_EVENT: "deep-link",
  commands: {
    localInfo: async () => ({ os: null, shell: "/bin/sh", home: "/home/me" }),
    appStatus: () => appStatus(),
    setup: (p: string, d: string) => setup(p, d),
    pendingDeepLink: async () => null,
    lastReset: async () => null,
    listBackups: async () => [],
  },
}));
vi.mock("../features/prompts/PromptHost", () => ({ PromptHost: () => null }));
// Pairing's own flow is tested in onboarding/pairing.test.tsx; here only where it lands.
vi.mock("../features/onboarding/PairThisDevice", () => ({
  PairThisDevice: ({ onPaired }: { onPaired: () => void }) => <button onClick={onPaired}>paired-stub</button>,
}));
vi.mock("../features/tunnels/TunnelHost", () => ({ TunnelHost: () => null }));
vi.mock("../features/vaults/SyncHost", () => ({ SyncHost: () => null }));
vi.mock("../features/remote/RemoteHost", () => ({ RemoteHost: () => null }));
vi.mock("../features/hosts/HostsTab", () => ({ HostsTab: () => <div>hosts-stub</div> }));
vi.mock("../features/hosts/Keychain", () => ({ Keychain: () => null }));
let crashFor: string | null = null;
vi.mock("../features/terminal/TerminalView", () => ({
  TerminalView: ({ sessionId }: { sessionId: string }) => {
    if (sessionId === crashFor) throw new Error("render failed");
    return null;
  },
}));
import { useSessions } from "../state/sessions";
import { openEditor, showEditor, useUi } from "../state/ui";
import { App, Shell } from "./App";

beforeEach(() => {
  appStatus.mockReset();
  setup.mockReset();
});

it("clears the recovery key from the DOM after continue", async () => {
  appStatus.mockResolvedValue("Setup");
  setup.mockResolvedValue("SECRET-KEY-TEXT");
  render(<App />);
  await userEvent.click(await screen.findByRole("button", { name: /I'm new to Hopkeel/ }));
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
  expect(screen.getByRole("img", { name: "Hopkeel" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Close window" })).toBeInTheDocument();
  expect(await screen.findByRole("button", { name: /unlock/i })).toBeInTheDocument();
});

it("palette editors: New identity opens the Keychain and its flyover, Import returns to Hosts", async () => {
  render(<Shell />);
  expect(screen.getByRole("tab", { name: "Keychain" })).toHaveAttribute("aria-selected", "false");
  act(() => openEditor("identity"));
  expect(screen.getByRole("tab", { name: "Keychain" })).toHaveAttribute("aria-selected", "true");
  expect(screen.getByRole("dialog", { name: "New identity" })).toBeInTheDocument();
  act(() => openEditor("import"));
  expect(screen.getByRole("tab", { name: "Hosts" })).toHaveAttribute("aria-selected", "true");
  // The flyover belongs to the window, not a tab: it stays open on Hosts.
  expect(screen.getByRole("dialog", { name: "New identity" })).toBeInTheDocument();
  act(() => showEditor(null));
});

it("a crashed terminal panel is contained, says its session ended, and Reload reconnects it", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {}); // React logs the caught error
  useSessions.setState({ sessions: {} });
  const s = useSessions.getState();
  const a = s.open({ quick: "a@a" }, "alpha");
  const b = s.open({ quick: "b@b" }, "bravo");
  s.markUp(a, "b");
  s.markUp(b, "b");
  crashFor = a;
  render(<Shell />);
  // Only alpha's panel failed; its view unmounted (ending the backend session), so the store says closed.
  expect(screen.getByRole("alert", { hidden: true })).toHaveTextContent("This panel hit an error");
  expect(useSessions.getState().sessions[a]?.state).toBe("closed");
  expect(useSessions.getState().sessions[b]?.state).toBe("up");
  // The other tabs and the title bar keep working.
  await userEvent.click(screen.getByRole("tab", { name: /Hosts/ }));
  expect(screen.getByText("hosts-stub")).toBeVisible();
  await userEvent.click(screen.getByRole("tab", { name: /bravo/ }));
  expect(screen.getByRole("tab", { name: /bravo/ })).toHaveAttribute("aria-selected", "true");
  expect(screen.getByRole("button", { name: "New tab" })).toBeEnabled();
  // Reload remounts the view as a reconnect (connecting, next attempt), and focus returns to its tab.
  crashFor = null;
  await userEvent.click(screen.getByRole("tab", { name: /alpha/ }));
  await userEvent.click(screen.getByRole("button", { name: "Reload panel" }));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(useSessions.getState().sessions[a]).toMatchObject({ state: "connecting", attempt: 1 });
  expect(screen.getByRole("tab", { name: /alpha/ })).toHaveFocus();
  useUi.setState({ active: "hosts" });
  vi.restoreAllMocks();
});

it("a device paired from the start screen goes straight to the app, with no recovery key screen", async () => {
  appStatus.mockResolvedValue("Setup");
  render(<App />);
  await userEvent.click(await screen.findByRole("button", { name: /I already use Hopkeel/ }));
  await userEvent.click(screen.getByRole("button", { name: "paired-stub" }));
  expect(await screen.findByText("hosts-stub")).toBeInTheDocument();
  expect(screen.queryByText(/Your recovery key/)).toBeNull();
  expect(setup).not.toHaveBeenCalled();
});
