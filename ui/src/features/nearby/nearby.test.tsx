import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { NearbyChange, NearbyScreen, PairingRequestDto } from "../../bindings";

// Every listener a name has (the screen's own and the nearby one), so a test can say what the backend emits.
const ev = vi.hoisted(() => ({ handlers: new Map<string, Set<(e: { payload: unknown }) => void>>() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, h: (e: { payload: unknown }) => void) => {
    const set = ev.handlers.get(name) ?? new Set();
    set.add(h);
    ev.handlers.set(name, set);
    return () => set.delete(h);
  },
}));
vi.mock("../../bindings", () => ({
  NEARBY_EVENT: "nearby",
  PAIRING_EVENT: "pairing",
  commands: {
    getNearbySetting: vi.fn(async () => true),
    putNearbySetting: vi.fn(async () => null),
    startNearby: vi.fn(async () => null),
    stopNearby: vi.fn(async () => null),
    findPairing: vi.fn(async () => []),
    approvePairing: vi.fn(),
    listDevices: vi.fn(async () => []),
    addMyDevice: vi.fn(),
    startPairing: vi.fn(),
    pairingStatus: vi.fn(async () => ({ state: "waiting" })),
    confirmPairing: vi.fn(),
    cancelPairing: vi.fn(async () => null),
    savePairingFile: vi.fn(),
    myKeys: vi.fn(async () => ({ name: "Marco", devices: [], fingerprint: "SHA256:x", recovery: "SHA256:r" })),
  },
}));
const dialog = vi.hoisted(() => ({ open: vi.fn(), save: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => dialog);
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { PairThisDevice } from "../onboarding/PairThisDevice";
import { AddDevice } from "../settings/AddDevice";
import { NearbySetting } from "../settings/NearbySetting";
import { JoinVault, openJoin } from "../vaults/join/JoinVault";
import { receivedNearby, setNearbySetting, useNearby } from "./useNearby";
import { NearbyNotice, NearbySection } from "./NearbySection";
import { vaultSummary } from "../../test/fixtures";

/** Invite's session alone, with its notice and section (its flyover is tested in Members.test). */
function InviteNearby() {
  const n = useNearby({ screen: "Invite", vault_id: "t1", invite_id: "i1" });
  return (
    <>
      <NearbyNotice n={n} side="listen" />
      <NearbySection n={n} side="listen" copy={{ looking: "Waiting", delivered: "Arrived" }} />
    </>
  );
}

const REQ: PairingRequestDto = {
  request_id: "r1",
  digest: "d1",
  words: ["lamp", "orbit", "cedar", "nine", "velvet", "harbor"],
  name: "studio-pc",
  os: "Linux",
  fingerprint: "SHA256:c4Nf 7hQa Rt2m Vx8e",
};
const team = vaultSummary({
  remote: "git@git.example.com:platform/v.git",
  role: "member",
  read_only: true,
  joining: "waiting",
});

/** The backend says `change` as `session`'s. */
const emit = (session: number, change: NearbyChange) =>
  act(() => ev.handlers.get("nearby")?.forEach((h) => h({ payload: { session, change } })));
/** The session the last start_nearby asked for, and its screen. */
const lastStart = (): [NearbyScreen, number] => {
  const calls = vi.mocked(commands.startNearby).mock.calls;
  const c = calls[calls.length - 1];
  if (!c) throw new Error("start_nearby was never called");
  return [c[0], c[1]];
};

beforeEach(() => {
  vi.clearAllMocks();
  ev.handlers.clear();
  vi.mocked(commands.getNearbySetting).mockResolvedValue(true);
  setNearbySetting(null);
  useHosts.setState({ vaults: [{ id: "v1", name: "Personal" }] as never }); // why: names only
});
afterEach(() => vi.useRealTimers());

async function addDeviceFinds(code = "K7F 4QX") {
  const u = userEvent.setup();
  const r = render(<AddDevice onClose={() => {}} />);
  await u.type(screen.getByLabelText("Code on the new device"), code);
  await u.click(screen.getByRole("button", { name: "Find" }));
  return { u, r };
}

it("nearby off: no nearby command that opens a socket is called and nothing nearby shows, on any screen", async () => {
  vi.mocked(commands.getNearbySetting).mockResolvedValue(false);
  await addDeviceFinds();
  // The short code only works nearby: off, it says so and how to go on.
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Finding nearby devices is off on this computer, so the code finds nothing. Turn it on in Settings › Devices, or paste the new device's long code.",
  );
  expect(commands.findPairing).not.toHaveBeenCalled();
  expect(screen.queryByRole("region", { name: "Nearby" })).toBeNull();
  useHosts.setState({ vaults: [team] });
  openJoin({ vaultId: "t1" });
  render(<JoinVault onClose={vi.fn()} />);
  await screen.findByRole("region", { name: "Joining" });
  await act(async () => {});
  render(<InviteNearby />);
  await pairStarts();
  expect(await screen.findByLabelText("Pairing code")).toBeVisible();
  await act(async () => {});
  expect(commands.startNearby).not.toHaveBeenCalled();
  expect(commands.stopNearby).not.toHaveBeenCalled();
  expect(screen.queryByRole("region", { name: "Nearby" })).toBeNull();
  expect(screen.queryByText("Also offering this code on your network")).toBeNull();
});

it("a malformed code says so and starts nothing nearby (not the blocked notice)", async () => {
  await addDeviceFinds("K7");
  await act(async () => {});
  expect(screen.getByRole("alert")).toHaveTextContent("The code is 6 letters and digits, as the new device shows it.");
  expect(commands.startNearby).not.toHaveBeenCalled();
  expect(screen.queryByText(/may block discovery/)).toBeNull();
  expect(screen.queryByRole("region", { name: "Nearby" })).toBeNull();
});

it("turning the setting off beside an open Add device hides its Nearby section and stops the session", async () => {
  const { u } = await addDeviceFinds();
  await screen.findByRole("region", { name: "Nearby" });
  const [, session] = lastStart();
  render(<NearbySetting />);
  const sw = screen.getByRole("switch", { name: "Find nearby devices while pairing or inviting" });
  await waitFor(() => expect(sw).toHaveAttribute("aria-checked", "true"));
  await u.click(sw);
  expect(commands.putNearbySetting).toHaveBeenCalledWith(false);
  expect(screen.queryByRole("region", { name: "Nearby" })).toBeNull();
  expect(commands.stopNearby).toHaveBeenCalledWith(session);
});

it("Add device: Find also listens nearby with the code; a request received nearby shows with the chip", async () => {
  await addDeviceFinds("k7f 4qx");
  await waitFor(() => expect(commands.startNearby).toHaveBeenCalled());
  const [scr, session] = lastStart();
  expect(scr).toEqual({ screen: "AddDevice", code: "k7f 4qx" });
  const sec = await screen.findByRole("region", { name: "Nearby" });
  expect(sec).toHaveTextContent("On this network");
  expect(sec).toHaveTextContent(/Looking on this network… · stops in (10:00|9:5\d)/);
  // The short code never goes to the repository (SS-R5): nothing is looked up there, and no error.
  expect(commands.findPairing).not.toHaveBeenCalled();
  expect(screen.queryByRole("alert")).toBeNull();
  // Another session's event (a stop and a quick start): ignored.
  emit(session + 1, { type: "Pairing", request: REQ });
  expect(screen.queryByRole("region", { name: "Found: studio-pc" })).toBeNull();
  emit(session, { type: "Pairing", request: REQ });
  const found = await screen.findByRole("region", { name: "Found: studio-pc" });
  expect(found).toHaveTextContent("Received over your network");
  expect(found).toHaveTextContent("lamp · orbit · cedar · nine · velvet · harbor");
  // The card shows and the session keeps listening: the new device asks for its approval over it.
  await act(async () => {});
  expect(commands.stopNearby).not.toHaveBeenCalledWith(session);
});

it("Stop stops that session and says nearby is off for now; closing stops it too", async () => {
  const { u, r } = await addDeviceFinds();
  const sec = await screen.findByRole("region", { name: "Nearby" });
  const [, session] = lastStart();
  await u.click(within(sec).getByRole("button", { name: "Stop looking nearby" }));
  expect(commands.stopNearby).toHaveBeenCalledWith(session);
  // The button went with the session: focus lands on the section, not the page.
  await waitFor(() => expect(screen.getByRole("region", { name: "Nearby" })).toHaveFocus());
  expect(screen.getByRole("region", { name: "Nearby" })).toHaveTextContent(
    "Off for nowNot looking. Requests still arrive through git.",
  );
  // Find again starts a new session.
  await u.click(screen.getByRole("button", { name: "Find" }));
  await waitFor(() => expect(commands.startNearby).toHaveBeenCalledTimes(2));
  const [, again] = lastStart();
  expect(again).not.toBe(session);
  r.unmount();
  expect(commands.stopNearby).toHaveBeenCalledWith(again);
});

it("a network that blocks discovery: one notice with Try again, which starts a new session", async () => {
  vi.mocked(commands.startNearby).mockRejectedValueOnce({ kind: "Unavailable", message: "no mDNS", details: null });
  const { u } = await addDeviceFinds();
  const notice = await screen.findByRole("alert");
  expect(notice).toHaveTextContent(
    "Couldn't reach devices on this network — it may block discovery. Hopkeel keeps using your repository.",
  );
  expect(notice).not.toHaveTextContent(/retr/i);
  expect(screen.getByRole("region", { name: "Nearby" })).toHaveTextContent("Off for now");
  await u.click(within(notice).getByRole("button", { name: "Try again" }));
  await waitFor(() => expect(commands.startNearby).toHaveBeenCalledTimes(2));
  expect(await screen.findByRole("region", { name: "Nearby" })).toHaveTextContent("Looking on this network…");
  await waitFor(() => expect(screen.getByRole("region", { name: "Nearby" })).toHaveFocus());
});

it("Add device, a nearby device tried another code: a neutral note, no field error (whose code failed is unknown)", async () => {
  const { u } = await addDeviceFinds("K7F 4QZ");
  await screen.findByRole("region", { name: "Nearby" });
  const [, session] = lastStart();
  emit(session, { type: "Ended", why: "wrong_code", reason: null });
  expect(screen.queryByRole("alert")).toBeNull();
  const notice = screen.getByRole("status");
  expect(notice).toHaveTextContent(
    "A nearby device tried a different code. If it was yours, check the code on the new device.",
  );
  expect(notice).not.toHaveTextContent(/didn't match/);
  const code = screen.getByLabelText("Code on the new device");
  expect(code).not.toHaveAttribute("aria-invalid");
  expect(code).not.toHaveAccessibleDescription();
  expect(screen.getByRole("region", { name: "Nearby" })).toHaveTextContent(
    "ClosedConnection closedNothing was approved. Requests still arrive through git.",
  );
  code.blur();
  await u.click(within(notice).getByRole("button", { name: "Enter code again" }));
  expect(code).toHaveFocus();
});

it("an unreadable network says why (N3)", async () => {
  await addDeviceFinds();
  await screen.findByRole("region", { name: "Nearby" });
  const [, session] = lastStart();
  emit(session, { type: "Ended", why: "failed", reason: "Couldn't read this network's settings" });
  expect(screen.getByRole("alert")).toHaveTextContent(
    "Couldn't read this network's settings. Hopkeel keeps using your repository.",
  );
});

it("Join, waiting: looks for the admin; no device accepting the code is N1's words with Try again", async () => {
  const u = userEvent.setup();
  useHosts.setState({ vaults: [team] });
  openJoin({ vaultId: "t1" });
  render(<JoinVault onClose={vi.fn()} />);
  const sec = await screen.findByRole("region", { name: "Nearby" });
  expect(sec).toHaveTextContent("Looking for the admin's computer on this network…");
  expect(sec).toHaveTextContent("You can also wait for the request to sync.");
  const [scr, session] = lastStart();
  expect(scr).toEqual({ screen: "Join", vault_id: "t1" });
  emit(session, { type: "Found", peers: 1 });
  expect(sec).toHaveTextContent("A device nearby is ready");
  emit(session, { type: "Ended", why: "wrong_code", reason: null });
  const notice = screen.getByRole("alert");
  expect(notice).toHaveTextContent(
    "No nearby device accepted the code — check it, or wait: the request still goes through your repository.",
  );
  expect(notice).not.toHaveTextContent(/wrong code|didn't match/i);
  await u.click(within(notice).getByRole("button", { name: "Try again" }));
  await waitFor(() => expect(commands.startNearby).toHaveBeenCalledTimes(2));
  expect(lastStart()[1]).not.toBe(session);
  // Once in, nothing to send: the session stops.
  act(() =>
    useHosts.setState({
      vaults: [{ ...team, joining: null, ready_to_send: 0, helper_sign_in: false }],
    }),
  );
  await waitFor(() => expect(commands.stopNearby).toHaveBeenCalledWith(lastStart()[1]));
  expect(screen.queryByRole("region", { name: "Nearby" })).toBeNull();
});

it("Join with nothing kept to send (after a restart): no Nearby section", async () => {
  vi.mocked(commands.startNearby).mockRejectedValueOnce({ kind: "NotFound", message: "join request", details: null });
  useHosts.setState({ vaults: [team] });
  openJoin({ vaultId: "t1" });
  render(<JoinVault onClose={vi.fn()} />);
  await waitFor(() => expect(commands.startNearby).toHaveBeenCalled());
  await act(async () => {});
  expect(screen.queryByRole("region", { name: "Nearby" })).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});

/** Pair this device up to its code, with "Also look on this network" ticked or not (fake timers: the status poll is
 * driven by the test). */
async function pairStarts(look = false) {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const u = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  vi.mocked(commands.startPairing).mockResolvedValue({
    code: "K7F 4QX",
    words: REQ.words,
    expires: 4_000_000_000,
    qr_width: 2,
    qr_dark: [true, false, false, true],
    long_code: "R4KQ 7XWM 2HTD 9PFN C3JV 6ZBA E8LS",
  });
  render(<PairThisDevice link={null} onPaired={() => {}} onExit={() => {}} />);
  await u.type(
    screen.getByLabelText("Personal vault repository address"),
    "git@git.example.com:you/hopkeel-personal.git",
  );
  await u.type(screen.getByLabelText("Passphrase for this device"), "a long new passphrase");
  await u.type(screen.getByLabelText("Confirm passphrase"), "a long new passphrase");
  await u.type(screen.getByLabelText("Device name"), "studio-pc");
  const box = screen.getByRole("checkbox", { name: "Also look on this network" });
  expect(box).not.toBeChecked();
  if (look) await u.click(box);
  await u.click(screen.getByRole("button", { name: "Start pairing" }));
  return u;
}
const poll = (
  st: { state: "waiting" | "expired" } | { state: "approved"; name: string; fingerprint: string; until: number },
) => {
  vi.mocked(commands.pairingStatus).mockResolvedValue(st);
  return act(() => vi.advanceTimersByTimeAsync(3100));
};

it("Pair this device, box unticked: no nearby call even with the setting on", async () => {
  await pairStarts(false);
  expect(await screen.findByLabelText("Pairing code")).toBeVisible();
  await act(async () => {});
  expect(commands.startNearby).not.toHaveBeenCalled();
  expect(screen.queryByText("Also offering this code on your network")).toBeNull();
});

it("Pair this device, box ticked: starts with the setting off, saves nothing; Cancel and expiry stop it", async () => {
  vi.mocked(commands.getNearbySetting).mockResolvedValue(false);
  let u = await pairStarts(true);
  expect(await screen.findByText("Also offering this code on your network")).toBeVisible();
  let [scr, session] = lastStart();
  expect(scr).toEqual({ screen: "PairThisDevice", opted_in: true });
  expect(screen.getByRole("button", { name: "Stop offering this code nearby" })).toBeVisible();
  await u.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(commands.stopNearby).toHaveBeenCalledWith(session));
  cleanup();
  vi.useRealTimers();
  u = await pairStarts(true);
  await screen.findByText("Also offering this code on your network");
  [, session] = lastStart();
  await poll({ state: "expired" });
  await screen.findByRole("heading", { name: "This code expired" });
  expect(commands.stopNearby).toHaveBeenCalledWith(session);
  expect(screen.queryByText("Also offering this code on your network")).toBeNull();
  expect(commands.putNearbySetting).not.toHaveBeenCalled();
  void u;
});

it("Pair this device: also offering the code; delivered nearby shows on the reverse check", async () => {
  await pairStarts(true);
  expect(await screen.findByText("Also offering this code on your network")).toBeVisible();
  const [scr, session] = lastStart();
  expect(scr).toEqual({ screen: "PairThisDevice", opted_in: true });
  emit(session, { type: "Ended", why: "delivered", reason: null });
  expect(screen.getByText("Request delivered over your network")).toBeVisible();
  await poll({
    state: "approved",
    name: "work-laptop",
    fingerprint: "SHA256:a9Tm Wq4L 7yKd zE1s",
    until: 4_000_000_000,
  });
  const check = await screen.findByRole("region", { name: "Check who approved this computer" });
  expect(check).toHaveTextContent("RequestReceived over your network");
  // The reverse check is unchanged: It matches / It doesn't match.
  expect(within(check).getByRole("button", { name: "It matches" })).toBeVisible();
  expect(commands.stopNearby).toHaveBeenCalledWith(session);
});

it("the setting: off by default, turned on and saved, and back off when saving fails", async () => {
  const u = userEvent.setup();
  vi.mocked(commands.getNearbySetting).mockResolvedValue(false);
  render(<NearbySetting />);
  const sw = screen.getByRole("switch", { name: "Find nearby devices while pairing or inviting" });
  await waitFor(() => expect(sw).toBeEnabled());
  expect(sw).toHaveAttribute("aria-checked", "false");
  expect(screen.getByText("Off")).toBeVisible();
  expect(screen.getByText("Off by default. Your repository is always used, with or without this.")).toBeVisible();
  await u.click(sw);
  expect(commands.putNearbySetting).toHaveBeenCalledWith(true);
  expect(sw).toHaveAttribute("aria-checked", "true");
  expect(screen.getByText("On")).toBeVisible();
  vi.mocked(commands.putNearbySetting).mockRejectedValueOnce({ kind: "Io", message: "disk full", details: null });
  await u.click(sw);
  expect(await screen.findByRole("alert")).toHaveTextContent("Couldn't save the setting: disk full");
  expect(sw).toHaveAttribute("aria-checked", "true");
});

it("Invite: a join request received nearby is marked for its approve card; another session's is not", async () => {
  render(<InviteNearby />);
  await waitFor(() => expect(commands.startNearby).toHaveBeenCalled());
  const [, session] = lastStart();
  emit(session + 1, { type: "Request", request_id: "r-stale" });
  emit(session, { type: "Request", request_id: "r1" });
  expect(receivedNearby.has("r1")).toBe(true);
  expect(receivedNearby.has("r-stale")).toBe(false);
  receivedNearby.clear();
});

it("Invite, a nearby device tried another code: the neutral note, Try again, no Enter code again", async () => {
  const u = userEvent.setup();
  render(<InviteNearby />);
  await waitFor(() => expect(commands.startNearby).toHaveBeenCalled());
  const [, session] = lastStart();
  emit(session, { type: "Ended", why: "wrong_code", reason: null });
  expect(screen.queryByRole("alert")).toBeNull();
  const note = screen.getByRole("status");
  expect(note).toHaveTextContent(
    "A nearby device tried a different code. If it was the person you invited, ask them to check their invite.",
  );
  expect(note).not.toHaveTextContent(/didn't match/);
  expect(within(note).queryByRole("button", { name: "Enter code again" })).toBeNull();
  await u.click(within(note).getByRole("button", { name: "Try again" }));
  await waitFor(() => expect(commands.startNearby).toHaveBeenCalledTimes(2));
});

it("a late git find never replaces a card nearby already showed", async () => {
  let answer: (v: PairingRequestDto[]) => void = () => {};
  vi.mocked(commands.findPairing).mockImplementationOnce(() => new Promise((r) => (answer = r)));
  const { u } = await addDeviceFinds();
  await screen.findByRole("region", { name: "Nearby" });
  // Still listening nearby, the long code is pasted too.
  await u.click(screen.getByRole("button", { name: "Paste long code" }));
  await u.type(screen.getByLabelText("Long code from the new device"), "R4KQ 7XWM 2HTD 9PFN C3JV 6ZBA E8LS");
  await u.click(screen.getByRole("button", { name: "Find" }));
  emit(lastStart()[1], { type: "Pairing", request: REQ });
  await screen.findByRole("region", { name: "Found: studio-pc" });
  await act(async () => answer([]));
  const found = screen.getByRole("region", { name: "Found: studio-pc" });
  expect(found).toHaveTextContent("Received over your network");
  expect(screen.queryByText(/No device is waiting/)).toBeNull();
});

it("a start the app refused as already stopped shows a line, not a blank section", async () => {
  vi.mocked(commands.startNearby).mockRejectedValueOnce({ kind: "Conflict", message: "stopped", details: null });
  await addDeviceFinds();
  expect(await screen.findByRole("region", { name: "Nearby" })).toHaveTextContent(
    "Off for nowNot looking. Requests still arrive through git.",
  );
});

it("turning the setting on waits for it to be saved before any screen starts", async () => {
  const u = userEvent.setup();
  vi.mocked(commands.getNearbySetting).mockResolvedValue(false);
  let saved: (v: null) => void = () => {};
  vi.mocked(commands.putNearbySetting).mockImplementationOnce(() => new Promise((r) => (saved = r)));
  render(
    <>
      <NearbySetting />
      <InviteNearby />
    </>,
  );
  const sw = screen.getByRole("switch", { name: "Find nearby devices while pairing or inviting" });
  await waitFor(() => expect(sw).toBeEnabled());
  await u.click(sw);
  await act(async () => {});
  expect(commands.startNearby).not.toHaveBeenCalled();
  await act(async () => saved(null));
  await waitFor(() => expect(commands.startNearby).toHaveBeenCalled());
  expect(sw).toHaveAttribute("aria-checked", "true");
});

/** Add device with no repository: a request received nearby, approved; its approval waits for the new device. */
async function approvedWithNoRepository() {
  const until = Math.floor(Date.now() / 1000) + 1800;
  vi.mocked(commands.approvePairing).mockResolvedValueOnce({
    vaults: [{ vault_id: "v1", name: "Personal", secrets: 3, waiting: 0, error: null, state: null }],
    approved: false,
    file_until: until,
    file_error: null,
  });
  const { u, r } = await addDeviceFinds();
  await screen.findByRole("region", { name: "Nearby" });
  const [, session] = lastStart();
  emit(session, { type: "Pairing", request: REQ });
  await screen.findByRole("region", { name: "Found: studio-pc" });
  expect(
    screen.getByText(
      "Approving sends studio-pc a first copy of your personal vault over this network, encrypted with the code. No repository needed.",
    ),
  ).toBeVisible();
  await u.click(screen.getByRole("button", { name: "Approve studio-pc" }));
  expect(await screen.findByRole("status")).toHaveTextContent(
    "Sending studio-pc its approval and a first copy of your personal vault over this network…",
  );
  // Still listening: the new device takes its approval over this session.
  expect(commands.stopNearby).not.toHaveBeenCalledWith(session);
  return { u, r, session, until };
}

it("Add device with no repository: the new device takes its approval nearby, and it's added", async () => {
  const { session } = await approvedWithNoRepository();
  emit(session, { type: "Ended", why: "delivered", reason: null });
  expect(await screen.findByText(/studio-pc added\./)).toBeVisible();
});

it("Add device with no repository, the new device never asked: why, and the routes still open (F10); a pairing file", async () => {
  const { u, session, until } = await approvedWithNoRepository();
  emit(session, { type: "Ended", why: "expired", reason: null });
  const why = await screen.findByRole("alert");
  expect(why).toHaveTextContent(
    "studio-pc isn't approved yetYour approval couldn't reach studio-pc. It isn't on this network, and Personal has no repository. Nothing was sent.",
  );
  const ways = screen.getByRole("list", { name: "Other ways" });
  expect(ways).toHaveTextContent("NearbyPut both computers on the same network, then approve again.");
  expect(ways).toHaveTextContent(
    "Through your repositoryPersonal has no repository yet. Back up to a repository first, then paste studio-pc's long code.",
  );
  expect(ways).toHaveTextContent(
    "Pairing fileSave a file and carry it to studio-pc. Works with no network and no repository.",
  );
  // Try again listens once more, for the same approval.
  await u.click(within(ways).getByRole("button", { name: "Try again" }));
  await waitFor(() => expect(commands.startNearby).toHaveBeenCalledTimes(2));
  expect(await screen.findByRole("status")).toHaveTextContent("Sending studio-pc its approval");
  emit(lastStart()[1], { type: "Ended", why: "expired", reason: null });
  await u.click(await screen.findByRole("button", { name: "Save pairing file…" }));
  const save = screen.getByRole("region", { name: "Save a pairing file for studio-pc" });
  expect(save).toHaveTextContent(
    "studio-pc isn't on this network, and Personal has no repository. Save a pairing file, carry it to studio-pc, and open it there.",
  );
  expect(save).toHaveTextContent("Opens onstudio-pc only. It's encrypted to the key in studio-pc's request.");
  const hhmm = (t: number) => {
    const d = new Date(t * 1000);
    return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  };
  expect(save).toHaveTextContent(`Valid until${hhmm(until)} today, 30 minutes from now`);
  dialog.save.mockResolvedValueOnce("/home/me/studio-pc-pairing.hopkeel");
  vi.mocked(commands.savePairingFile).mockResolvedValueOnce(until);
  await u.click(within(save).getByRole("button", { name: "Save pairing file…" }));
  expect(dialog.save).toHaveBeenCalledWith({ title: "Save pairing file", defaultPath: "studio-pc-pairing.hopkeel" });
  expect(commands.savePairingFile).toHaveBeenCalledWith("d1", "/home/me/studio-pc-pairing.hopkeel");
  expect(await screen.findByRole("status")).toHaveTextContent(
    "Saved studio-pc-pairing.hopkeelCarry it to studio-pc and open it there: Pair this device › Open pairing file.",
  );
});

it("Add device with a repository, a request that came nearby: added, and the session stays for a new device with none", async () => {
  useHosts.setState({
    vaults: [
      { id: "v1", name: "Personal", role: "owner", remote: "git@git.example.com:you/hopkeel-personal.git" },
    ] as never,
  }); // why: the fields Add device reads
  vi.mocked(commands.approvePairing).mockResolvedValueOnce({
    vaults: [{ vault_id: "v1", name: "Personal", secrets: 3, waiting: 0, error: null, state: null }],
    approved: true,
    file_until: Math.floor(Date.now() / 1000) + 1800,
    file_error: null,
  });
  const { u, r } = await addDeviceFinds();
  await screen.findByRole("region", { name: "Nearby" });
  const [, session] = lastStart();
  emit(session, { type: "Pairing", request: REQ });
  await screen.findByRole("region", { name: "Found: studio-pc" });
  // With a repository the first copy isn't said to go over the network.
  expect(screen.queryByText(/No repository needed/)).toBeNull();
  await u.click(screen.getByRole("button", { name: "Approve studio-pc" }));
  expect(await screen.findByText(/studio-pc added\./)).toBeVisible();
  await act(async () => {});
  expect(commands.stopNearby).not.toHaveBeenCalledWith(session);
  r.unmount();
  expect(commands.stopNearby).toHaveBeenCalledWith(session);
});
