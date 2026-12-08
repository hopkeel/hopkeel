import { act, cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { PairingRequestDto, PairingStatusDto } from "../../bindings";

const ev = vi.hoisted(() => ({ handlers: new Map<string, (e: { payload: unknown }) => void>() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, h: (e: { payload: unknown }) => void) => {
    ev.handlers.set(name, h);
    return () => ev.handlers.delete(name);
  },
}));
const REQ: PairingRequestDto = {
  request_id: "r1",
  digest: "d1",
  words: ["lamp", "orbit", "cedar", "nine", "velvet", "harbor"],
  name: "studio-pc",
  os: "Linux",
  fingerprint: "SHA256:c4Nf 7hQa Rt2m Vx8e",
};
vi.mock("../../bindings", () => ({
  PAIRING_EVENT: "pairing",
  NEARBY_EVENT: "nearby",
  commands: {
    // With no repository, Pair this device looks on this network whatever the setting says.
    startNearby: vi.fn(async () => null),
    stopNearby: vi.fn(async () => null),
    // Nearby off (its default): the screens call nothing that opens a socket.
    getNearbySetting: vi.fn(async () => false),
    findPairing: vi.fn(),
    approvePairing: vi.fn(),
    listDevices: vi.fn(async () => [
      { id: "new", name: "studio-pc", fingerprint: "SHA256:c4Nf 7hQa Rt2m Vx8e", this: false, added: 0, missing: [] },
    ]),
    addMyDevice: vi.fn(),
    startPairing: vi.fn(),
    pairingStatus: vi.fn(),
    confirmPairing: vi.fn(),
    cancelPairing: vi.fn(async () => null),
    openPairingFile: vi.fn(),
    savePairingFile: vi.fn(),
  },
}));
const dialog = vi.hoisted(() => ({ open: vi.fn(), save: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => dialog);
const clip = vi.hoisted(() => ({ copyText: vi.fn(async () => {}) }));
vi.mock("../../app/clipboard", () => clip);
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { AddDevice } from "../settings/AddDevice";
import { PairThisDevice } from "./PairThisDevice";

const LONG = "R4KQ 7XWM 2HTD 9PFN C3JV 6ZBA E8LS";
const STARTED = {
  code: "K7F 4QX",
  words: REQ.words,
  expires: 4_000_000_000,
  qr_width: 2,
  qr_dark: [true, false, false, true],
  long_code: LONG,
};
const UNTIL = 4_000_000_000;
/** Add device, pasting the new device's long code (the repository route). */
async function findByLongCode(u: ReturnType<typeof user>, code = LONG) {
  await u.click(screen.getByRole("button", { name: "Paste long code" }));
  const field = screen.getByLabelText("Long code from the new device");
  await u.clear(field);
  await u.type(field, code);
  await u.click(screen.getByRole("button", { name: "Find" }));
  return field;
}
const vrow = (vault_id: string, name: string, error: string | null = null) => ({
  vault_id,
  name,
  secrets: error ? 0 : 46,
  waiting: 0,
  error,
  state: null,
});

beforeEach(() => {
  vi.clearAllMocks();
  vi.useFakeTimers({ shouldAdvanceTime: true });
  useHosts.setState({
    vaults: [
      { id: "v1", name: "Personal" },
      { id: "t1", name: "Platform team" },
    ] as never,
  }); // why: names only
});
afterEach(() => vi.useRealTimers());
const user = () => userEvent.setup({ advanceTimers: vi.advanceTimersByTime });

async function newDeviceStarts(u: ReturnType<typeof user>) {
  await u.type(
    screen.getByLabelText("Personal vault repository address"),
    "git@git.example.com:you/hopkeel-personal.git",
  );
  await u.type(screen.getByLabelText("Passphrase for this device"), "a long new passphrase");
  await u.type(screen.getByLabelText("Confirm passphrase"), "a long new passphrase");
  await u.type(screen.getByLabelText("Device name"), "studio-pc");
  await u.click(screen.getByRole("button", { name: "Start pairing" }));
}
const poll = (st: PairingStatusDto) => {
  vi.mocked(commands.pairingStatus).mockResolvedValue(st);
  return act(() => vi.advanceTimersByTimeAsync(3100));
};

/** Expired on both sides: the new device offers a new code; the existing one says so. */
async function expiredBothSides(u: ReturnType<typeof user>) {
  vi.mocked(commands.startPairing).mockResolvedValue(STARTED);
  const nd = render(<PairThisDevice link={null} onPaired={() => {}} onExit={() => {}} />);
  await newDeviceStarts(u);
  await screen.findByLabelText("Pairing code");
  await poll({ state: "expired" });
  expect(await screen.findByRole("heading", { name: "This code expired" })).toBeInTheDocument();
  await u.click(screen.getByRole("button", { name: "Show a new code" }));
  expect(commands.startPairing).toHaveBeenCalledTimes(2);
  expect(await screen.findByLabelText("Pairing code")).toBeInTheDocument();
  nd.unmount();

  vi.mocked(commands.findPairing).mockResolvedValueOnce([REQ]);
  vi.mocked(commands.approvePairing).mockRejectedValueOnce({
    kind: "Conflict",
    message: "this pairing request has expired: start again on the new device",
    details: null,
  });
  render(<AddDevice onClose={() => {}} />);
  await findByLongCode(u, LONG.toLowerCase());
  expect(commands.findPairing).toHaveBeenCalledWith(LONG.toLowerCase());
  await u.click(await screen.findByRole("button", { name: "Approve studio-pc" }));
  const gone = await screen.findByRole("alert");
  expect(gone).toHaveTextContent("This request expired");
  expect(gone).toHaveTextContent("Ask for a new code on studio-pc and enter it again.");
}

it("pairing_both_sides_success_wrong_expired", async () => {
  const u = user();
  // New device: sign in, the code, its QR code and the words; waiting.
  vi.mocked(commands.startPairing).mockResolvedValue(STARTED);
  vi.mocked(commands.confirmPairing).mockResolvedValue([]);
  const onPaired = vi.fn();
  const nd = render(<PairThisDevice link={null} onPaired={onPaired} onExit={() => {}} />);
  await newDeviceStarts(u);
  expect(commands.startPairing).toHaveBeenCalledWith("a long new passphrase", "studio-pc", {
    url: "git@git.example.com:you/hopkeel-personal.git",
    auth: { type: "Agent" },
    ca_pem: null,
    token: null,
  });
  expect(await screen.findByLabelText("Pairing code")).toHaveTextContent("K7F 4QX");
  expect(screen.getByRole("img", { name: "Pairing code K7F 4QX" })).toBeInTheDocument();
  expect(screen.getByLabelText("Words to compare")).toHaveTextContent("lamp · orbit · cedar · nine · velvet · harbor");
  await poll({ state: "waiting" });
  expect(screen.getByRole("status")).toHaveTextContent("Waiting for approval…");
  nd.unmount();

  // Existing device: through the repository, a wrong long code finds nothing.
  vi.mocked(commands.findPairing).mockResolvedValueOnce([]).mockResolvedValueOnce([REQ]);
  vi.mocked(commands.approvePairing).mockResolvedValueOnce({
    vaults: [vrow("v1", "Personal"), vrow("t1", "Platform team")],
    approved: true,
    file_until: null,
    file_error: null,
  });
  const ex = render(<AddDevice onClose={() => {}} />);
  const code = await findByLongCode(u, "R4KQ 7XWM 2HTD 9PFN C3JV 6ZBA E8LZ");
  expect(await screen.findByRole("alert")).toHaveTextContent("No device is waiting with this long code.");
  expect(code).toHaveAttribute("aria-invalid", "true");
  // The right code: words, name, OS, fingerprint; Approve sends the digest of exactly what was shown.
  await u.clear(code);
  await u.type(code, LONG);
  await u.click(screen.getByRole("button", { name: "Find" }));
  expect(commands.findPairing).toHaveBeenLastCalledWith(LONG);
  const found = await screen.findByRole("region", { name: "Found: studio-pc" });
  expect(found).toHaveTextContent("Linux");
  expect(found).toHaveTextContent("lamp · orbit · cedar · nine · velvet · harbor");
  expect(found).toHaveTextContent("SHA256:c4Nf 7hQa Rt2m Vx8e");
  await u.click(screen.getByRole("button", { name: "Approve studio-pc" }));
  expect(commands.approvePairing).toHaveBeenCalledWith("r1", "d1", true);
  expect(await screen.findByText(/studio-pc added\./)).toBeInTheDocument();
  expect(screen.getByRole("list", { name: "Vaults" })).toHaveTextContent("Platform team46 secrets re-encrypted");
  ex.unmount();

  // New device: approved, the reverse check, It matches: paired (no recovery key on this device).
  render(<PairThisDevice link={null} onPaired={onPaired} onExit={() => {}} />);
  await newDeviceStarts(u);
  await screen.findByLabelText("Pairing code");
  await poll({ state: "approved", name: "work-laptop", fingerprint: "SHA256:a9Tm Wq4L 7yKd zE1s", until: UNTIL });
  const check = await screen.findByRole("region", { name: "Check who approved this computer" });
  expect(check).toHaveTextContent("Approved bywork-laptopFingerprintSHA256:a9Tm Wq4L 7yKd zE1s");
  expect(check).toHaveTextContent("Check this matches Settings › Devices on work-laptop.");
  await u.click(within(check).getByRole("button", { name: "It matches" }));
  expect(commands.confirmPairing).toHaveBeenCalledWith("SHA256:a9Tm Wq4L 7yKd zE1s", true);
  await u.click(await screen.findByRole("button", { name: "Continue" }));
  expect(onPaired).toHaveBeenCalled();
  expect(document.body.textContent).not.toMatch(/recovery key/i);
  cleanup();
  vi.mocked(commands.startPairing).mockClear();
  await expiredBothSides(u);
});

it("a withdrawn request closes its card; a vault that missed the device retries add_my_device", async () => {
  const u = user();
  vi.mocked(commands.findPairing).mockResolvedValue([REQ]);
  vi.mocked(commands.approvePairing).mockResolvedValueOnce({
    vaults: [vrow("v1", "Personal"), vrow("t1", "Platform team", "this vault is still syncing")],
    approved: true,
    file_until: null,
    file_error: null,
  });
  vi.mocked(commands.addMyDevice).mockResolvedValueOnce(vrow("t1", "Platform team"));
  render(<AddDevice onClose={() => {}} />);
  await findByLongCode(u);
  await screen.findByRole("region", { name: "Found: studio-pc" });
  act(() => ev.handlers.get("pairing")?.({ payload: { type: "Withdrawn", request_id: "r1" } }));
  expect(screen.queryByRole("region", { name: "Found: studio-pc" })).toBeNull();
  expect(screen.getByRole("alert")).toHaveTextContent("That request is gone");
  await u.click(screen.getByRole("button", { name: "Find" }));
  await u.click(await screen.findByRole("button", { name: "Approve studio-pc" }));
  await u.click(await screen.findByRole("button", { name: "Add studio-pc to Platform team" }));
  expect(commands.addMyDevice).toHaveBeenCalledWith("t1", "new");
  expect(await screen.findByRole("list", { name: "Vaults" })).not.toHaveTextContent("still syncing");
});

it("It doesn't match cancels and goes back to the start screen; nothing is trusted", async () => {
  const u = user();
  vi.mocked(commands.startPairing).mockResolvedValue(STARTED);
  const onExit = vi.fn();
  render(<PairThisDevice link={null} onPaired={() => {}} onExit={onExit} />);
  await newDeviceStarts(u);
  await screen.findByLabelText("Pairing code");
  await poll({ state: "approved", name: "work-laptop", fingerprint: "SHA256:x", until: UNTIL });
  await u.click(await screen.findByRole("button", { name: "It doesn't match" }));
  expect(commands.cancelPairing).toHaveBeenCalled();
  expect(commands.confirmPairing).not.toHaveBeenCalled();
  expect(onExit).toHaveBeenCalledWith(expect.stringMatching(/Nothing was trusted/));
});

it("a confirm that can't reach the repository keeps the pairing; It matches can be pressed again", async () => {
  const u = user();
  vi.mocked(commands.startPairing).mockResolvedValue(STARTED);
  vi.mocked(commands.confirmPairing)
    .mockRejectedValueOnce({ kind: "Network", message: "the remote could not be reached", details: null })
    .mockResolvedValueOnce([]);
  render(<PairThisDevice link={null} onPaired={() => {}} onExit={() => {}} />);
  await newDeviceStarts(u);
  await screen.findByLabelText("Pairing code");
  await poll({ state: "approved", name: "work-laptop", fingerprint: "SHA256:x", until: UNTIL });
  await u.click(await screen.findByRole("button", { name: "It matches" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("the remote could not be reached");
  expect(commands.cancelPairing).not.toHaveBeenCalled();
  await u.click(screen.getByRole("button", { name: "It matches" }));
  expect(await screen.findByRole("heading", { name: "Paired with work-laptop" })).toBeInTheDocument();
});

it("Back waits while the pairing starts", async () => {
  const u = user();
  vi.mocked(commands.startPairing).mockReturnValueOnce(new Promise(() => {}));
  render(<PairThisDevice link={null} onPaired={() => {}} onExit={() => {}} />);
  await newDeviceStarts(u);
  expect(screen.getByRole("button", { name: "Back" })).toBeDisabled();
});

it("the code expiring keeps the pairing for a file; the approval expiring on the reverse check goes back to the start screen", async () => {
  const u = user();
  const now = Math.floor(Date.now() / 1000);
  vi.mocked(commands.startPairing).mockResolvedValue({ ...STARTED, expires: now + 4 });
  vi.mocked(commands.pairingStatus).mockResolvedValue({ state: "waiting" });
  const onExit = vi.fn();
  const { unmount } = render(<PairThisDevice link={null} onPaired={() => {}} onExit={onExit} />);
  await newDeviceStarts(u);
  await screen.findByLabelText("Pairing code");
  await act(() => vi.advanceTimersByTimeAsync(5000));
  expect(await screen.findByRole("heading", { name: "This code expired" })).toBeInTheDocument();
  // Not cancelled: a pairing file saved in time still opens here.
  expect(commands.cancelPairing).not.toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "Open pairing file…" })).toBeEnabled();
  unmount();
  expect(commands.cancelPairing).toHaveBeenCalledTimes(1);
  vi.mocked(commands.startPairing).mockResolvedValue(STARTED);
  render(<PairThisDevice link={null} onPaired={() => {}} onExit={onExit} />);
  await newDeviceStarts(u);
  await screen.findByLabelText("Pairing code");
  await poll({
    state: "approved",
    name: "work-laptop",
    fingerprint: "SHA256:x",
    until: Math.floor(Date.now() / 1000) + 5,
  });
  await screen.findByRole("button", { name: "It matches" });
  await act(() => vi.advanceTimersByTimeAsync(3000));
  expect(onExit).toHaveBeenCalledWith(expect.stringMatching(/approval expired.*Nothing was trusted/));
  expect(commands.cancelPairing).toHaveBeenCalledTimes(2);
});

it("the approval expiring while It matches is being confirmed never says nothing was trusted: the confirm decides", async () => {
  const u = user();
  vi.mocked(commands.startPairing).mockResolvedValue(STARTED);
  let settle: (v: never[]) => void = () => {};
  vi.mocked(commands.confirmPairing).mockReturnValueOnce(new Promise((r) => (settle = r)));
  const onExit = vi.fn();
  render(<PairThisDevice link={null} onPaired={() => {}} onExit={onExit} />);
  await newDeviceStarts(u);
  await screen.findByLabelText("Pairing code");
  await poll({
    state: "approved",
    name: "work-laptop",
    fingerprint: "SHA256:x",
    until: Math.floor(Date.now() / 1000) + 5,
  });
  await u.click(await screen.findByRole("button", { name: "It matches" }));
  await act(() => vi.advanceTimersByTimeAsync(4000));
  expect(onExit).not.toHaveBeenCalled();
  await act(async () => settle([]));
  expect(await screen.findByRole("heading", { name: "Paired with work-laptop" })).toBeInTheDocument();
  expect(onExit).not.toHaveBeenCalled();
});

/** Pair this device with no repository: only the passphrase and name. */
async function startsWithNoRepository(u: ReturnType<typeof user>) {
  await u.type(screen.getByLabelText("Passphrase for this device"), "a long new passphrase");
  await u.type(screen.getByLabelText("Confirm passphrase"), "a long new passphrase");
  await u.type(screen.getByLabelText("Device name"), "home-pc");
  const box = screen.getByRole("checkbox", { name: "Also look on this network" });
  expect(box).toBeChecked();
  expect(box).toBeDisabled();
  await u.click(screen.getByRole("button", { name: "Start pairing" }));
}

it("with a repository, the long code shows to copy; with none, no long code and nearby is on", async () => {
  const u = user();
  vi.mocked(commands.startPairing).mockResolvedValue(STARTED);
  render(<PairThisDevice link={null} onPaired={() => {}} onExit={() => {}} />);
  await newDeviceStarts(u);
  const routes = await screen.findByRole("region", { name: "Not on the same network?" });
  expect(within(routes).getByLabelText("Long code")).toHaveTextContent(LONG);
  await u.click(within(routes).getByRole("button", { name: "Copy" }));
  expect(clip.copyText).toHaveBeenCalledWith(LONG);
  expect(await within(routes).findByRole("status")).toHaveTextContent("Copied.");
  cleanup();

  vi.mocked(commands.startPairing).mockResolvedValue({ ...STARTED, long_code: null });
  render(<PairThisDevice link={null} onPaired={() => {}} onExit={() => {}} />);
  await startsWithNoRepository(u);
  expect(commands.startPairing).toHaveBeenLastCalledWith("a long new passphrase", "home-pc", null);
  const none = await screen.findByRole("region", { name: "Not on the same network?" });
  expect(within(none).queryByLabelText("Long code")).toBeNull();
  expect(within(none).getByRole("button", { name: "Open pairing file…" })).toBeVisible();
  expect(screen.queryByText(/repository reached/)).toBeNull();
});

it("a pairing file: its checks and words, They match pairs; with no repository, Not backed up", async () => {
  const u = user();
  vi.mocked(commands.startPairing).mockResolvedValue({ ...STARTED, long_code: null });
  vi.mocked(commands.confirmPairing).mockResolvedValue([]);
  dialog.open.mockResolvedValue("/home/me/Downloads/home-pc-pairing.hopkeel");
  vi.mocked(commands.openPairingFile).mockResolvedValue({
    state: "opened",
    name: "work-laptop",
    fingerprint: "SHA256:c4Nf 7hQa Rt2m Vx8e",
    words: REQ.words,
    until: Math.floor(new Date(2030, 0, 1, 14, 42).getTime() / 1000),
  });
  render(<PairThisDevice link={null} onPaired={() => {}} onExit={() => {}} />);
  await startsWithNoRepository(u);
  await u.click(await screen.findByRole("button", { name: "Open pairing file…" }));
  expect(commands.openPairingFile).toHaveBeenCalledWith("/home/me/Downloads/home-pc-pairing.hopkeel");
  const card = await screen.findByRole("region", { name: "Open pairing file" });
  expect(card).toHaveTextContent("home-pc-pairing.hopkeel");
  expect(within(card).getByRole("list", { name: "Checks" })).toHaveTextContent(
    "Made for this computer's requestSigned by work-laptop, one of your devicesStill valid, until 14:42",
  );
  expect(card).toHaveTextContent("Do these words match work-laptop's screen?");
  expect(within(card).getByLabelText("Words to compare")).toHaveTextContent(REQ.words.join(" · "));
  expect(commands.confirmPairing).not.toHaveBeenCalled();
  await u.click(within(card).getByRole("button", { name: "They match" }));
  expect(commands.confirmPairing).toHaveBeenCalledWith("SHA256:c4Nf 7hQa Rt2m Vx8e", true);
  const done = await screen.findByRole("region", { name: "Paired with work-laptop" });
  expect(done).toHaveTextContent("Your personal vault came in a pairing file from work-laptop.");
  expect(done).toHaveTextContent("Approved bywork-laptopFingerprintSHA256:c4Nf 7hQa Rt2m Vx8e");
  expect(within(done).getByRole("note")).toHaveTextContent(
    "Not backed upPersonal has no repository, so work-laptop and home-pc each keep their own copy. A change on one doesn't reach the other.",
  );
  expect(within(done).getByRole("button", { name: "Back up to a repository…" })).toBeVisible();
});

it("a refused pairing file says why, what to do, and that nothing was trusted", async () => {
  const u = user();
  vi.mocked(commands.startPairing).mockResolvedValue({ ...STARTED, long_code: null });
  dialog.open.mockResolvedValue("/tmp/x.hopkeel");
  render(<PairThisDevice link={null} onPaired={() => {}} onExit={() => {}} />);
  await startsWithNoRepository(u);
  const cases = [
    [
      { state: "refused", why: "other_computer", until: null },
      "This pairing file is for another computer",
      "It was saved for a different pairing request. On your other device, save a new pairing file for this computer. Nothing was trusted on this computer.",
    ],
    [
      { state: "refused", why: "expired", until: Math.floor(new Date(2030, 0, 1, 14, 42).getTime() / 1000) },
      "This pairing file has expired",
      "It worked until 14:42. Show a new code here, then save a new file on your other device. Nothing was trusted on this computer.",
    ],
    [
      { state: "refused", why: "changed", until: null },
      "This pairing file was changed",
      "It doesn't match what your other device signed. Don't use it. Save a new one on your other device. Nothing was trusted on this computer.",
    ],
  ] as const;
  for (const [dto, title, line] of cases) {
    vi.mocked(commands.openPairingFile).mockResolvedValueOnce(dto);
    await u.click(await screen.findByRole("button", { name: "Open pairing file…" }));
    const card = await screen.findByRole("region", { name: title });
    expect(within(card).getByRole("alert")).toHaveTextContent(line);
    expect(within(card).queryByRole("button", { name: "Show a new code" }) !== null).toBe(dto.why === "expired");
    await u.click(within(card).getByRole("button", { name: "Back" }));
  }
  expect(commands.confirmPairing).not.toHaveBeenCalled();
});
