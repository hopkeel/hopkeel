import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { HostStep, KeySummary } from "../../bindings";

const { commands, channels } = vi.hoisted(() => ({
  channels: [] as { onmessage: (m: unknown) => void }[],
  commands: {
    installKey: vi.fn(async () => "run1"),
    rotateKey: vi.fn(async () => "run2"),
    cancelRun: vi.fn(async () => null),
    listHosts: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "v", name: "personal" })),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
  },
}));
vi.mock("../../bindings", () => ({ commands }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
    constructor() {
      channels.push(this);
    }
  },
}));
import { useHosts } from "../../state/hosts";
import { useNotices } from "../notify/store";
import { InstallKeyDialog } from "./InstallKeyDialog";
import { RotateKeyDialog } from "./RotateKeyDialog";
import { isHostStep, isKeyEvent } from "./keySteps";

const key: KeySummary = {
  id: "k1",
  label: "ops-2020",
  key_type: "ssh-ed25519",
  fingerprint: "SHA256:abc",
  has_passphrase: false,
  vault_id: "v",
  used_by: ["i1"],
  hosts: 2,
  created: "2020-01-01",
};
const hostRow = (id: string, label: string) => ({
  id,
  label,
  folder: [],
  hostname: `${label}.example`,
  port: 22,
  tags: [],
  chain_labels: [],
  username: "ops",
  identity: "ops",
  auth: "key" as const,
  terminal: null,
  totp: false,
});
const send = (e: HostStep) => act(() => channels[channels.length - 1]!.onmessage({ type: "Step", data: e }));
const finish = () => act(() => channels[channels.length - 1]!.onmessage({ type: "Finished" }));

beforeEach(() => {
  channels.length = 0;
  useNotices.setState({ items: [] });
  Object.values(commands).forEach((f) => f.mockClear());
  // oxlint-disable-next-line typescript/no-unsafe-type-assertion -- test fixture: only the fields the dialogs read
  useHosts.setState({ hosts: [hostRow("h1", "web-1"), hostRow("h2", "db-1")] as never });
});

it("isHostStep accepts the backend's shapes and rejects others", () => {
  expect(isHostStep({ host_id: "h", step: { type: "Queued" } })).toBe(true);
  expect(isHostStep({ host_id: "h", step: { type: "Failed", data: "no" } })).toBe(true);
  expect(isHostStep({ host_id: "h", step: { type: "Rotated", data: { old_removed: false } } })).toBe(true);
  expect(isHostStep({ host_id: "h", step: { type: "Rotated", data: {} } })).toBe(false);
  expect(isHostStep({ host_id: "h", step: { type: "Failed" } })).toBe(false);
  expect(isHostStep({ host_id: "h", step: { type: "Nope" } })).toBe(false);
  expect(isHostStep({ step: { type: "Queued" } })).toBe(false);
  expect(isHostStep(null)).toBe(false);
  expect(isKeyEvent({ type: "Finished" })).toBe(true);
  expect(isKeyEvent({ type: "Step", data: { host_id: "h", step: { type: "Queued" } } })).toBe(true);
  expect(isKeyEvent({ type: "Step", data: { host_id: "h" } })).toBe(false);
  expect(isKeyEvent({ host_id: "h", step: { type: "Queued" } })).toBe(false);
});

it("InstallKeyDialog installs on the chosen hosts and lists each host's result", async () => {
  render(<InstallKeyDialog k={key} onClose={() => {}} />);
  const install = screen.getByRole("button", { name: "Install" });
  expect(install).toBeDisabled();
  await userEvent.click(screen.getByRole("checkbox", { name: /db-1/ }));
  await userEvent.click(install);
  expect(commands.installKey).toHaveBeenCalledWith("k1", ["h2"], expect.anything());
  send({ host_id: "h2", step: { type: "Queued" } });
  const rows = () => within(screen.getByRole("table", { name: "Hosts" })).getAllByRole("row");
  expect(rows()).toHaveLength(2);
  expect(within(rows()[1]!).getByText("db-1")).toBeInTheDocument();
  expect(within(rows()[1]!).getByText("Waiting")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Cancel" })).toBeEnabled();
  send({ host_id: "h2", step: { type: "Failed", data: "exit 1: \u001b[31mdenied" } });
  // Remote text is shown neutralised.
  expect(within(rows()[1]!).getByText("exit 1: \\x1b[31mdenied")).toBeInTheDocument();
  expect(screen.getByRole("status")).toHaveTextContent("1 of 1 finished · 1 failed");
  // Still running until the backend says the run is over.
  expect(screen.getByRole("button", { name: "Cancel" })).toBeInTheDocument();
  await finish();
  expect(screen.getByRole("button", { name: "Close" })).toBeInTheDocument();
});

it("InstallKeyDialog Cancel cancels the run", async () => {
  render(<InstallKeyDialog k={key} onClose={() => {}} />);
  await userEvent.click(screen.getByRole("checkbox", { name: /web-1/ }));
  await userEvent.click(screen.getByRole("button", { name: "Install" }));
  send({ host_id: "h1", step: { type: "Connecting" } });
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(commands.cancelRun).toHaveBeenCalledWith("run1");
});

it("RotateKeyDialog confirms with the key and host count, then shows each step", async () => {
  render(<RotateKeyDialog k={key} onClose={() => {}} />);
  const name = screen.getByRole("textbox", { name: "New key name" });
  await userEvent.clear(name);
  await userEvent.type(name, "ops-2026");
  await userEvent.click(screen.getByRole("button", { name: "Rotate…" }));
  expect(commands.rotateKey).not.toHaveBeenCalled();
  const confirm = screen.getByRole("dialog", { name: "Rotate ops-2020?" });
  expect(confirm).toHaveTextContent("2 hosts");
  await userEvent.click(within(confirm).getByRole("button", { name: "Rotate key" }));
  expect(commands.rotateKey).toHaveBeenCalledWith(
    "k1",
    { label: "ops-2026", key_type: "ed25519", passphrase: null },
    null,
    expect.anything(),
  );
  send({ host_id: "h1", step: { type: "Queued" } });
  send({ host_id: "h2", step: { type: "Queued" } });
  send({ host_id: "h1", step: { type: "Verified" } });
  send({ host_id: "h2", step: { type: "Verifying" } });
  const table = screen.getByRole("table", { name: "Hosts" });
  expect(within(table).getByText("New key works · waiting for the others")).toBeInTheDocument();
  expect(within(table).getByText("Signing in with the new key…")).toBeInTheDocument();
  send({ host_id: "h2", step: { type: "Failed", data: "The new key was not accepted" } });
  send({ host_id: "h1", step: { type: "NotSwitched", data: "Another host failed; nothing was switched" } });
  expect(within(table).getByText("Not switched: Another host failed; nothing was switched")).toBeInTheDocument();
  expect(screen.getByRole("status")).toHaveTextContent("2 of 2 finished · 1 failed · No identity switched");
  expect(commands.listKeys).not.toHaveBeenCalled();
  await finish();
  // A finished rotation reloads keys and identities.
  expect(commands.listKeys).toHaveBeenCalled();
  // And says so in the notification panel.
  expect(useNotices.getState().items).toMatchObject([
    { kind: "notice", title: "Rotate ops-2020 finished", source: "Keychain" },
  ]);
});

it("RotateKeyDialog reports a switch whose old line stayed", async () => {
  render(<RotateKeyDialog k={key} onClose={() => {}} />);
  await userEvent.click(screen.getByRole("button", { name: "Rotate…" }));
  await userEvent.click(screen.getByRole("button", { name: "Rotate key" }));
  send({ host_id: "h1", step: { type: "Rotated", data: { old_removed: true } } });
  send({ host_id: "h2", step: { type: "RemoveFailed", data: "connection lost" } });
  const table = screen.getByRole("table", { name: "Hosts" });
  expect(within(table).getByText("Rotated")).toBeInTheDocument();
  expect(within(table).getByText("Switched; old key not removed: connection lost")).toBeInTheDocument();
  expect(screen.getByRole("status")).not.toHaveTextContent("No identity switched");
});

it("a refused rotation keeps the passphrase, so a retry is still encrypted (ui-b I1)", async () => {
  commands.rotateKey.mockRejectedValueOnce({ kind: "Conflict", message: "busy", details: null });
  render(<RotateKeyDialog k={key} onClose={() => {}} />);
  await userEvent.type(screen.getByLabelText("Passphrase (optional)"), "pw");
  await userEvent.click(screen.getByRole("button", { name: "Rotate…" }));
  await userEvent.click(screen.getByRole("button", { name: "Rotate key" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("busy");
  expect(screen.getByLabelText("Passphrase (optional)")).toHaveValue("pw");
  await userEvent.click(screen.getByRole("button", { name: "Rotate…" }));
  await userEvent.click(screen.getByRole("button", { name: "Rotate key" }));
  expect(commands.rotateKey).toHaveBeenLastCalledWith(
    "k1",
    expect.objectContaining({ passphrase: "pw" }),
    null,
    expect.anything(),
  );
});

it("Close comes back after Cancel when the run never ends (T18)", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    commands.cancelRun.mockRejectedValueOnce({ kind: "NotFound", message: "run", details: null });
    const onClose = vi.fn();
    render(<InstallKeyDialog k={key} onClose={onClose} />);
    await userEvent.click(screen.getByRole("checkbox", { name: /web-1/ }));
    await userEvent.click(screen.getByRole("button", { name: "Install" }));
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await userEvent.click(await screen.findByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

it("Close also comes back 10 s after a Cancel that was accepted but never finished (T18)", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    render(<InstallKeyDialog k={key} onClose={() => {}} />);
    await userEvent.click(screen.getByRole("checkbox", { name: /web-1/ }));
    await userEvent.click(screen.getByRole("button", { name: "Install" }));
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
    await act(async () => vi.advanceTimersByTime(10_000));
    expect(screen.getByRole("button", { name: "Close" })).toBeInTheDocument();
  } finally {
    vi.useRealTimers();
  }
});

it("a run with no hosts ends when the backend says so", async () => {
  render(<RotateKeyDialog k={{ ...key, hosts: 0 }} onClose={() => {}} />);
  await userEvent.click(screen.getByRole("button", { name: "Rotate…" }));
  await userEvent.click(screen.getByRole("button", { name: "Rotate key" }));
  expect(screen.getByRole("button", { name: "Cancel" })).toBeInTheDocument();
  await finish();
  expect(screen.getByRole("button", { name: "Close" })).toBeInTheDocument();
  expect(screen.getByRole("status")).toHaveTextContent("0 of 0 finished");
});

it("Cancel before the run id arrives is applied when it does", async () => {
  let resolve: (id: string) => void = () => {};
  commands.installKey.mockImplementationOnce(() => new Promise<string>((r) => (resolve = r)));
  render(<InstallKeyDialog k={key} onClose={() => {}} />);
  await userEvent.click(screen.getByRole("checkbox", { name: /web-1/ }));
  await userEvent.click(screen.getByRole("button", { name: "Install" }));
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(commands.cancelRun).not.toHaveBeenCalled();
  await act(async () => resolve("run9"));
  expect(commands.cancelRun).toHaveBeenCalledWith("run9");
});

it("step cells show an icon plus their text: spinner while working, check when done, cross with the reason (A-07)", async () => {
  render(<InstallKeyDialog k={key} onClose={() => {}} />);
  await userEvent.click(screen.getByRole("checkbox", { name: /web-1/ }));
  await userEvent.click(screen.getByRole("checkbox", { name: /db-1/ }));
  await userEvent.click(screen.getByRole("button", { name: "Install" }));
  send({ host_id: "h1", step: { type: "Installing" } });
  send({ host_id: "h2", step: { type: "Queued" } });
  const table = () => screen.getByRole("table", { name: "Hosts" });
  const cell = (text: string) => {
    const s = within(table()).getByText(text);
    expect(s.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
    return s;
  };
  expect(cell("Adding the key…").querySelector("svg")).toHaveClass("status-spin");
  expect(cell("Waiting").querySelector("svg")).toHaveClass("status-spin");
  send({ host_id: "h1", step: { type: "Added" } });
  send({ host_id: "h2", step: { type: "Failed", data: "denied" } });
  expect(cell("Added").querySelector("path")).toHaveAttribute("d", "M3 8.5 6.5 12 13 4.5");
  expect(cell("denied").querySelector("path")).toHaveAttribute("d", "M4 4l8 8M12 4l-8 8");
  expect(cell("denied")).toHaveAttribute("data-state", "failed");
});
