import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useEffect, useState } from "react";
import { expect, it, vi } from "vitest";

const connect = vi.fn((..._a: unknown[]) => new Promise<string>(() => {}));
// What the next unlock answers: "NeedsCode" when two-step unlock is on.
const unlockAs = { status: "Unlocked" };
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage = () => {};
  },
}));
vi.mock("../bindings", () => ({
  MENU_SETTINGS_EVENT: "menu-settings",
  commands: {
    localInfo: async () => ({ os: null, shell: "/bin/sh", home: "/home/me" }),
    appStatus: async () => "Locked",
    listBackups: async () => [],
    unlock: async () => unlockAs.status,
    submitUnlockCode: async () => ({ type: "Unlocked" }),
    lock: async () => {},
    connect: (...a: unknown[]) => connect(...a),
    sessionClose: async () => {},
    cancelConnect: async () => null,
    sessionAck: async () => {},
    sessionWrite: async () => {},
    sessionResize: async () => {},
  },
}));
vi.mock("../features/prompts/PromptHost", () => ({ PromptHost: () => null }));
vi.mock("../features/tunnels/TunnelHost", () => ({ TunnelHost: () => null }));
vi.mock("../features/vaults/SyncHost", () => ({ SyncHost: () => null }));
vi.mock("../features/remote/RemoteHost", () => ({ RemoteHost: () => null }));
vi.mock("../features/hosts/Keychain", () => ({ Keychain: () => null }));
// Stands in for the host list loading after unlock, as HostsTab's refresh does.
vi.mock("../features/hosts/HostsTab", async () => {
  const { useHosts } = await import("../state/hosts");
  return {
    HostsTab: () => {
      useEffect(() => {
        useHosts.setState({ hosts: [host("h1", "prod-db"), host("h3", "staging-web")], loaded: true });
      }, []);
      return null;
    },
  };
});
// The real connect path (useSession) with a stand-in terminal.
vi.mock("../features/terminal/TerminalView", async () => {
  const { useSession } = await import("../features/terminal/useSession");
  const term = () => ({
    cols: 80,
    rows: 24,
    reset() {},
    write() {},
    onData: () => ({ dispose() {} }),
    onBinary: () => ({ dispose() {} }),
    onResize: () => ({ dispose() {} }),
  });
  return {
    TerminalView: ({ sessionId }: { sessionId: string }) => {
      const [t] = useState(term);
      // why: the hook only calls the members the stand-in provides; a real xterm cannot run in jsdom.
      useSession(sessionId, t as unknown as Parameters<typeof useSession>[1]);
      return null;
    },
  };
});
import type { HostSummary } from "../bindings";
import { listCommands } from "../features/palette/commands";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { TABS_KEY } from "../state/tabs";
import { App } from "./App";

function host(id: string, label: string): HostSummary {
  return {
    id,
    label,
    hostname: `${label}.example`,
    folder: [],
    port: 22,
    tags: [],
    chain_labels: [],
    chain_ids: [],
    vault_id: "v",
    totp: false,
    startup_snippet: null,
    username: null,
    identity: null,
    auth: null,
    terminal: null,
  };
}

const unlock = async () => {
  await userEvent.type(await screen.findByLabelText("Passphrase"), "a-long-enough-pass");
  await userEvent.click(screen.getByRole("button", { name: "Unlock" }));
};

it("nothing restores or connects while locked, even with hosts loaded; unlock restores and connects the active tab", async () => {
  localStorage.setItem(
    TABS_KEY,
    JSON.stringify({
      tabs: [
        { kind: "host", hostId: "h1", pinned: true },
        { kind: "host", hostId: "h3", pinned: false },
      ],
      active: 1,
    }),
  );
  render(<App />);
  await screen.findByLabelText("Passphrase");
  // Locked with a loaded host list: still nothing.
  act(() => useHosts.setState({ hosts: [host("h1", "prod-db"), host("h3", "staging-web")], loaded: true }));
  expect(useSessions.getState().sessions).toEqual({});
  expect(connect).not.toHaveBeenCalled();
  act(() => useHosts.setState({ hosts: [], loaded: false }));

  await unlock();
  await vi.waitFor(() => expect(connect).toHaveBeenCalledTimes(1));
  expect(connect.mock.calls[0]?.[0]).toBe("h3");
  expect(Object.values(useSessions.getState().sessions).map((s) => [s.title, s.state])).toEqual([
    ["prod-db", "idle"],
    ["staging-web", "connecting"],
  ]);

  // Lock from the palette: back to the unlock screen, sessions gone, nothing new connects.
  await act(async () => {
    await listCommands()
      .find((c) => c.id === "vault.lock")
      ?.run();
  });
  await screen.findByLabelText("Passphrase");
  expect(useSessions.getState().sessions).toEqual({});
  expect(connect).toHaveBeenCalledTimes(1);
  act(() => useHosts.setState({ hosts: [host("h1", "prod-db"), host("h3", "staging-web")], loaded: true }));
  expect(useSessions.getState().sessions).toEqual({});
  expect(connect).toHaveBeenCalledTimes(1);
  act(() => useHosts.setState({ hosts: [], loaded: false }));

  // Unlock again with two-step on: while the code is pending (NeedsCode) nothing restores or connects, even with the
  // host list loaded; the accepted code then restores as before.
  unlockAs.status = "NeedsCode";
  await unlock();
  const code = await screen.findByLabelText("One-time code");
  act(() => useHosts.setState({ hosts: [host("h1", "prod-db"), host("h3", "staging-web")], loaded: true }));
  expect(useSessions.getState().sessions).toEqual({});
  expect(connect).toHaveBeenCalledTimes(1);
  act(() => useHosts.setState({ hosts: [], loaded: false }));
  await userEvent.type(code, "123456");
  await vi.waitFor(() => expect(connect).toHaveBeenCalledTimes(2));
  expect(Object.values(useSessions.getState().sessions).map((s) => s.title)).toEqual(["prod-db", "staging-web"]);
});
