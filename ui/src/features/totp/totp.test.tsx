import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { TotpCode, TotpTarget } from "../../bindings";

vi.mock("../../bindings", () => ({
  commands: {
    totpCode: vi.fn(),
    setTotp: vi.fn(async () => null),
    setTotpOptions: vi.fn(async () => null),
    removeTotp: vi.fn(async () => null),
    firstSecret: vi.fn(async () => null),
    firstSecretDone: vi.fn(async () => null),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => null),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
  },
}));
import { commands } from "../../bindings";
import { copyText } from "../../app/clipboard";
import { TotpCard } from "./TotpCard";
import { TotpField } from "./TotpField";

const KEY = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
const code = (p: Partial<TotpCode> = {}): TotpCode => ({
  code: "482913",
  remaining: 18,
  digits: 6,
  period: 30,
  algorithm: "Sha1",
  from: { type: "Own" },
  autofill: true,
  auto_send: false,
  ...p,
});
const HOST: TotpTarget = { type: "Host", value: "h1" };
const totpCode = vi.mocked(commands.totpCode);
const writeText = vi.fn(async (_text: string) => {});

beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("empty field: a password-type paste input, saved and cleared, and the key never stays in the DOM", async () => {
  totpCode.mockResolvedValueOnce(null).mockResolvedValue(code());
  const { container } = render(<TotpField target={HOST} />);
  const input = await screen.findByLabelText("Paste key or otpauth:// link");
  expect(input).toHaveAttribute("type", "password");
  expect(screen.getByRole("group", { name: "One-time code (TOTP)" })).toHaveTextContent("not set");
  await userEvent.type(input, KEY);
  await userEvent.click(screen.getByRole("button", { name: "Save one-time code key" }));
  expect(commands.setTotp).toHaveBeenCalledWith(HOST, KEY);
  // The host list refreshes, so the rail card and palette learn the host now has a code.
  await waitFor(() => expect(commands.listHosts).toHaveBeenCalled());
  // Set: the live code, Replace… and Remove; the paste input is gone with its value.
  expect(await screen.findByText("482 913")).toBeInTheDocument();
  expect(screen.getByText("18 s")).toBeInTheDocument();
  expect(screen.queryByLabelText("Paste key or otpauth:// link")).toBeNull();
  expect(container.innerHTML).not.toContain(KEY);
  expect(screen.getByRole("button", { name: "Replace…" })).toBeInTheDocument();
  expect(screen.getByRole("group", { name: "One-time code (TOTP)" })).toHaveTextContent("set here");
  // Replace… shows an empty input again, never the saved key.
  await userEvent.click(screen.getByRole("button", { name: "Replace…" }));
  expect(screen.getByLabelText("Paste key or otpauth:// link")).toHaveValue("");
});

it("a one-time code key saved for a team vault's host asks the first-secret confirm first (owner R2 F5)", async () => {
  const { useHosts } = await import("../../state/hosts");
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    hosts: [{ id: "h1", label: "db-5", folder: ["prod"], vault_id: "t1" }] as never,
  });
  vi.mocked(commands.firstSecret).mockResolvedValue({ vault: "Platform team", names: [] });
  totpCode.mockResolvedValue(null);
  render(<TotpField target={HOST} />);
  await userEvent.type(await screen.findByLabelText("Paste key or otpauth:// link"), KEY);
  await userEvent.click(screen.getByRole("button", { name: "Save one-time code key" }));
  const ask = await screen.findByRole("dialog", { name: "Save the one-time code key for db-5 in Platform team?" });
  expect(commands.firstSecret).toHaveBeenCalledWith("t1", ["prod"]);
  expect(commands.setTotp).not.toHaveBeenCalled();
  await userEvent.click(within(ask).getByRole("button", { name: "Cancel" }));
  expect(commands.setTotp).not.toHaveBeenCalled();
  useHosts.setState({ hosts: [] });
});

it("a member's one-time code key can't be replaced, removed or pasted when only admins change keys and passwords", async () => {
  const { useHosts } = await import("../../state/hosts");
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [
      { id: "t1", name: "ARIA Team Vault", role: "member", read_only: false, admin_only_secrets: true },
    ] as never,
    hosts: [
      { id: "h1", label: "db-5", folder: ["prod"], vault_id: "t1" },
      { id: "h2", label: "db-6", folder: ["prod"], vault_id: "t1" },
    ] as never,
  });
  totpCode.mockImplementation(async (t: TotpTarget) => (t.type === "Host" && t.value === "h1" ? code() : null));
  render(<TotpField target={HOST} />);
  const remove = await screen.findByRole("button", { name: "Remove one-time code" });
  expect(remove).toBeDisabled();
  expect(remove).toHaveAccessibleDescription("Only admins can add, change or remove keys and passwords in this vault.");
  expect(screen.getByRole("button", { name: "Replace…" })).toBeDisabled();
  // Fill options change no sealed value: still the member's.
  expect(screen.getByRole("switch", { name: "Fill in the code when the server asks" })).toBeEnabled();
  render(<TotpField target={{ type: "Host", value: "h2" }} />);
  expect(await screen.findByLabelText("Paste key or otpauth:// link")).toBeDisabled();
  useHosts.setState({ hosts: [], vaults: [] });
});

it("the note sits behind an info button (tooltip), not under the field", async () => {
  totpCode.mockResolvedValue(null);
  render(<TotpField target={HOST} />);
  const info = await screen.findByRole("button", { name: "About one-time codes" });
  expect(info).toHaveAccessibleDescription(expect.stringContaining("Secret sealed in the vault (like passwords)."));
  expect(screen.queryByText(/^Secret sealed in the vault/, { selector: ".totp-note" })).toBeNull();
});

it("input errors show inline and keep the typed value", async () => {
  totpCode.mockResolvedValue(null);
  vi.mocked(commands.setTotp).mockRejectedValueOnce({ kind: "InvalidInput", message: "codes must have 6 or 8 digits" });
  render(<TotpField target={HOST} />);
  const input = await screen.findByLabelText("Paste key or otpauth:// link");
  await userEvent.type(input, "otpauth://totp/x?secret=A&digits=7{Enter}");
  expect(await screen.findByRole("alert")).toHaveTextContent("codes must have 6 or 8 digits");
  expect(input).toHaveAttribute("aria-invalid", "true");
});

it("own code: the fill switch and Send automatically save options; Remove removes", async () => {
  totpCode.mockResolvedValue(code());
  render(<TotpField target={HOST} />);
  const sw = await screen.findByRole("switch", { name: "Fill in the code when the server asks" });
  expect(sw).toHaveAttribute("aria-checked", "true");
  await userEvent.click(screen.getByRole("checkbox", { name: /send automatically/i }));
  expect(commands.setTotpOptions).toHaveBeenCalledWith(HOST, true, true);
  await userEvent.click(sw);
  expect(commands.setTotpOptions).toHaveBeenCalledWith(HOST, false, false);
  await userEvent.click(screen.getByRole("button", { name: "Remove one-time code" }));
  expect(commands.removeTotp).toHaveBeenCalledWith(HOST);
  await waitFor(() => expect(commands.listHosts).toHaveBeenCalledTimes(3));
});

it("an inherited code is shown dimmed with its source, and can be overridden", async () => {
  totpCode.mockResolvedValue(code({ from: { type: "Folder", value: ["prod"] } }));
  render(<TotpField target={HOST} />);
  const row = screen.getByRole("group", { name: "One-time code (TOTP)" });
  expect(await within(row).findByText("482 913")).toBeInTheDocument();
  expect(row).toHaveTextContent("from prod");
  expect(row.querySelector(".irow-edit")).toHaveAttribute("data-dim", "true");
  expect(within(row).queryByRole("button", { name: "Replace…" })).toBeNull();
  expect(within(row).queryByRole("switch")).toBeNull();
  expect(within(row).getByLabelText("Paste key or otpauth:// link")).toBeInTheDocument();
});

it("an unsaved host or identity asks to save first", () => {
  render(<TotpField target={null} />);
  expect(screen.getByText("Save first to add a one-time code.")).toBeInTheDocument();
  expect(totpCode).not.toHaveBeenCalled();
});

it("the rail card refetches once at the period boundary, with one timer", async () => {
  vi.useFakeTimers();
  totpCode.mockResolvedValueOnce(code({ remaining: 5 })).mockResolvedValue(code({ code: "111222", remaining: 30 }));
  render(<TotpCard hostId="h1" />);
  await act(async () => {});
  expect(screen.getByText("482 913")).toBeInTheDocument();
  expect(totpCode).toHaveBeenCalledTimes(1);
  await act(async () => vi.advanceTimersByTimeAsync(4_900));
  expect(totpCode).toHaveBeenCalledTimes(1);
  await act(async () => vi.advanceTimersByTimeAsync(200));
  expect(totpCode).toHaveBeenCalledTimes(2);
  expect(screen.getByText("111 222")).toBeInTheDocument();
  expect(vi.getTimerCount()).toBe(1);
});

it("Copy writes the code and clears the clipboard after 30 s, unless Hopkeel copied since", async () => {
  vi.useFakeTimers();
  totpCode.mockResolvedValue(code({ remaining: 30 }));
  render(<TotpCard hostId="h1" />);
  await act(async () => {});
  await act(async () => fireEvent.click(screen.getByRole("button", { name: "Copy code" })));
  expect(writeText).toHaveBeenLastCalledWith("482913");
  expect(screen.getByRole("status")).toHaveTextContent("Copied · clears in 30 s");
  await act(async () => vi.advanceTimersByTimeAsync(29_000));
  expect(writeText).not.toHaveBeenCalledWith("");
  await act(async () => vi.advanceTimersByTimeAsync(1_000));
  expect(writeText).toHaveBeenLastCalledWith("");

  writeText.mockClear();
  await act(async () => fireEvent.click(screen.getByRole("button", { name: "Copy code" })));
  await act(async () => copyText("ssh-ed25519 AAAA"));
  await act(async () => vi.advanceTimersByTimeAsync(31_000));
  expect(writeText).not.toHaveBeenCalledWith("");
});

it("the rail card shows nothing when no code resolves", async () => {
  totpCode.mockResolvedValue(null);
  const { container } = render(<TotpCard hostId="h1" />);
  await waitFor(() => expect(totpCode).toHaveBeenCalled());
  expect(container).toBeEmptyDOMElement();
});

it("a failed fetch shows its error and retries once at the next period boundary", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(1_111_111_100_000); // 20 s into a 30 s step: the boundary is 10 s away
  totpCode.mockRejectedValueOnce({ kind: "Locked", message: "the vault is locked" }).mockResolvedValue(code());
  render(<TotpCard hostId="h1" />);
  await act(async () => {});
  expect(screen.getByText("the vault is locked")).toBeInTheDocument();
  expect(vi.getTimerCount()).toBe(1);
  await act(async () => vi.advanceTimersByTimeAsync(9_900));
  expect(totpCode).toHaveBeenCalledTimes(1);
  await act(async () => vi.advanceTimersByTimeAsync(200));
  expect(totpCode).toHaveBeenCalledTimes(2);
  expect(screen.getByText("482 913")).toBeInTheDocument();
});

it("the retry timer is cleared on unmount", async () => {
  vi.useFakeTimers();
  totpCode.mockRejectedValue({ kind: "Locked", message: "the vault is locked" });
  const { unmount } = render(<TotpCard hostId="h1" />);
  await act(async () => {});
  expect(vi.getTimerCount()).toBe(1);
  unmount();
  expect(vi.getTimerCount()).toBe(0);
});

it("the field says what storing the code key here trades away, under the switch", async () => {
  totpCode.mockResolvedValue(code());
  const { container } = render(<TotpField target={HOST} />);
  await screen.findByRole("switch", { name: "Fill in the code when the server asks" });
  const note = screen.getByText(/Storing the code key here means anyone who can unlock this vault/);
  expect(note).toHaveClass("note");
  expect(note).toHaveTextContent(
    "Storing the code key here means anyone who can unlock this vault — or gets your passphrase and device files — can pass both sign-in checks for this server. Save it only where convenience matters more than the second check.",
  );
  // Under the switch: it follows the fill options in the field.
  const sw = container.querySelector(".totp-opt");
  expect(sw && sw.compareDocumentPosition(note) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
});

it("the rail card's Copy carries a one-line version of the trade-off", async () => {
  totpCode.mockResolvedValue(code());
  render(<TotpCard hostId="h1" />);
  const copy = await screen.findByRole("button", { name: "Copy code" });
  expect(copy).toHaveAccessibleDescription(/Anyone who can unlock this vault can pass both sign-in checks/);
});
