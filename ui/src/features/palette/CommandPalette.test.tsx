import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const lock = vi.fn(async () => null), appStatus = vi.fn(async () => "Unlocked");
vi.mock("../../bindings", () => ({ commands: { lock: () => lock(), appStatus: () => appStatus(), unlock: vi.fn() } }));
vi.mock("../prompts/PromptHost", () => ({ PromptHost: () => null }));
vi.mock("../hosts/HostsTab", () => ({ HostsTab: () => <div>hosts-stub</div> }));
vi.mock("../hosts/Keychain", () => ({ Keychain: () => null }));
vi.mock("../terminal/TerminalView", () => ({ TerminalView: () => null }));
import { App } from "../../app/App";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";

const host = { id: "h1", label: "db-1", folder: ["prod"], hostname: "10.0.0.1", port: 22, tags: [], chain_labels: [] };
beforeEach(() => {
  lock.mockClear();
  useSessions.setState({ sessions: {} });
  useHosts.setState({ hosts: [host] });
});

async function openPalette() {
  render(<App />);
  await screen.findByText("hosts-stub");
  await userEvent.keyboard("{Control>}k{/Control}");
  return screen.findByRole("combobox");
}

it("palette offers quick connect for user@host:port first", async () => {
  const input = await openPalette();
  await userEvent.type(input, "root@10.1.2.3:2222");
  const opts = screen.getAllByRole("option");
  expect(opts[0]).toHaveTextContent("Quick connect to root@10.1.2.3:2222");
});

it("bare unknown hostname offers quick connect first", async () => {
  const input = await openPalette();
  await userEvent.type(input, "build.example.com");
  expect(screen.getAllByRole("option")[0]).toHaveTextContent("Quick connect to build.example.com");
});

it("palette Enter on host result opens session", async () => {
  const input = await openPalette();
  await userEvent.type(input, "db");
  expect(screen.getAllByRole("option")[0]).toHaveTextContent("Connect: prod/db-1");
  await userEvent.keyboard("{Enter}");
  expect(Object.values(useSessions.getState().sessions)[0].hostId).toBe("h1");
  await waitFor(() => expect(screen.queryByRole("combobox")).toBeNull());
});

it("palette Lock vault calls lock and returns to unlock screen", async () => {
  const input = await openPalette();
  await userEvent.type(input, "lock");
  await userEvent.keyboard("{Enter}");
  expect(await screen.findByRole("button", { name: /unlock/i })).toBeInTheDocument();
  expect(lock).toHaveBeenCalled();
  expect(useHosts.getState().hosts).toEqual([]);
});

it("Ctrl/Cmd+K opens palette and Escape restores focus", async () => {
  render(<App />);
  await screen.findByText("hosts-stub");
  const btn = screen.getByRole("button", { name: "Open command palette" });
  btn.focus();
  await userEvent.keyboard("{Control>}k{/Control}");
  expect(await screen.findByRole("combobox")).toHaveFocus();
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("combobox")).toBeNull());
  await waitFor(() => expect(btn).toHaveFocus());
});
