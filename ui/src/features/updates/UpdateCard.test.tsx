import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { act } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import type { InstallEvent } from "../../bindings";

vi.mock("../../bindings", () => ({ commands: { checkUpdate: vi.fn(), installUpdate: vi.fn() } }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
  },
}));
import { commands } from "../../bindings";
import { useSessions, type Session } from "../../state/sessions";
import { useSettings } from "../../state/tabs";
import { useUi } from "../../state/ui";
import { useEdits } from "../files/useEdits";
import { AboutUpdates, checkedWhen } from "./AboutUpdates";
import { UpdateCard } from "./UpdateCard";
import { LATER_KEY, checkNow, install, readLater, useUpdates, watchUpdates } from "./updates";

const READY = { kind: "Ready", version: "0.2.1", notes: "### Fixed\n\n- **Pairing files open on Windows.**" } as const;

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  useUpdates.setState({
    found: null,
    checkedAt: null,
    checking: false,
    checkError: null,
    installing: null,
    installError: null,
    later: null,
  });
  useSettings.setState({ restoreTabs: true });
  useUi.setState({ editorDirty: null, snippetDirty: null });
  useEdits.setState({ rows: {} });
  useSessions.setState({ sessions: {} });
  vi.mocked(commands.checkUpdate).mockResolvedValue(READY);
});

it("a_found_update_shows_its_card_and_installs_nothing_until_clicked", async () => {
  await act(() => checkNow());
  render(<UpdateCard />);
  expect(screen.getByRole("heading", { name: "Hopkeel 0.2.1 is ready" })).toBeInTheDocument();
  expect(screen.getByText(`You have ${APP_VERSION}. Here's what changes:`)).toBeInTheDocument();
  expect(screen.getByText("Pairing files open on Windows.").tagName).toBe("B");
  expect(commands.installUpdate).not.toHaveBeenCalled();
  vi.mocked(commands.installUpdate).mockReturnValue(new Promise(() => {}));
  await userEvent.click(screen.getByRole("button", { name: "Install and restart" }));
  expect(commands.installUpdate).toHaveBeenCalledTimes(1);
  expect(screen.getByRole("heading", { name: "Installing Hopkeel 0.2.1" })).toBeInTheDocument();
  expect(screen.getByText("Downloading")).toBeInTheDocument();
});

it("install_steps_follow_the_events", async () => {
  await act(() => checkNow());
  let send: (e: InstallEvent) => void = () => {};
  vi.mocked(commands.installUpdate).mockImplementation((ch) => {
    // why: the mocked Channel is a plain object whose onmessage the store set.
    send = (e) => (ch as unknown as { onmessage: (e: InstallEvent) => void }).onmessage(e);
    return new Promise(() => {});
  });
  render(<UpdateCard />);
  await userEvent.click(screen.getByRole("button", { name: "Install and restart" }));
  act(() => send({ kind: "Downloading", percent: 62 }));
  expect(screen.getByRole("progressbar", { name: "Download" })).toHaveAttribute("value", "62");
  act(() => send({ kind: "Verified" }));
  expect(screen.getByText("Downloaded")).toBeInTheDocument();
  expect(screen.getByText("Checked the signature")).toBeInTheDocument();
  expect(screen.getByText("Restarting")).toBeInTheDocument();
});

it("later_hides_the_card_for_that_version_and_about_keeps_install", async () => {
  await act(() => checkNow());
  render(
    <>
      <UpdateCard />
      <AboutUpdates />
    </>,
  );
  await userEvent.click(screen.getByRole("button", { name: "Later" }));
  expect(screen.queryByRole("heading", { name: "Hopkeel 0.2.1 is ready" })).toBeNull();
  expect(localStorage.getItem(LATER_KEY)).toBe("0.2.1");
  expect(screen.getByText("Hopkeel 0.2.1 is ready")).toBeInTheDocument();
  expect(screen.getByText("Checked at launch and once a day.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Install and restart" })).toBeInTheDocument();
  expect(commands.installUpdate).not.toHaveBeenCalled();
});

it("a_bad_signature_is_said_and_nothing_restarts", async () => {
  await act(() => checkNow());
  vi.mocked(commands.installUpdate).mockRejectedValue({
    kind: "BadSignature",
    message: "The download's signature doesn't match the key built into Hopkeel, so it wasn't installed.",
    details: null,
  });
  render(<AboutUpdates />);
  await userEvent.click(screen.getByRole("button", { name: "Install and restart" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("doesn't match the key built into Hopkeel");
});

it("the_placeholder_key_says_it_cant_install_and_offers_no_check", async () => {
  vi.mocked(commands.checkUpdate).mockResolvedValue({
    kind: "NotSetUp",
    message: "This build of Hopkeel can't install updates: it has no update signing key.",
  });
  await act(() => checkNow());
  render(
    <>
      <UpdateCard />
      <AboutUpdates />
    </>,
  );
  expect(screen.getByText(/can't install updates/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Install and restart" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Check now" })).toBeNull();
});

it("nothing_new_says_this_is_the_newest_and_when_it_checked", async () => {
  vi.mocked(commands.checkUpdate).mockResolvedValue({ kind: "UpToDate" });
  render(<AboutUpdates />);
  await userEvent.click(screen.getByRole("button", { name: "Check now" }));
  expect(await screen.findByText(`Hopkeel ${APP_VERSION} is the newest version`)).toBeInTheDocument();
  expect(screen.getByText("Checked just now.")).toBeInTheDocument();
  const now = new Date("2026-12-07T15:00:00").getTime();
  expect(checkedWhen(new Date("2026-12-07T09:14:00").getTime(), now)).toBe("Last checked today at 09:14.");
});

it("a_failed_check_stays_quiet_unless_asked_by_hand", async () => {
  vi.mocked(commands.checkUpdate).mockRejectedValue({ kind: "Update", message: "offline", details: null });
  render(<AboutUpdates />);
  await act(() => checkNow());
  expect(screen.queryByRole("alert")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Check now" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Couldn't check: offline");
});

it("updates_are_checked_at_launch_and_once_a_day", async () => {
  vi.useFakeTimers();
  vi.mocked(commands.checkUpdate).mockResolvedValue({ kind: "UpToDate" });
  const stop = watchUpdates();
  await vi.advanceTimersByTimeAsync(0);
  expect(commands.checkUpdate).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(24 * 60 * 60 * 1000);
  expect(commands.checkUpdate).toHaveBeenCalledTimes(2);
  stop();
  await vi.advanceTimersByTimeAsync(24 * 60 * 60 * 1000);
  expect(commands.checkUpdate).toHaveBeenCalledTimes(2);
  vi.useRealTimers();
  expect(commands.installUpdate).not.toHaveBeenCalled();
});

it("the_card_says_tabs_reconnect_only_when_restore_open_tabs_is_on", async () => {
  await act(() => checkNow());
  render(<UpdateCard />);
  const note = () => screen.getByText(/^Nothing installs until you choose Install and restart\./);
  expect(note()).toHaveTextContent(
    "Nothing installs until you choose Install and restart. Open tabs reconnect after the restart.",
  );
  act(() => useSettings.setState({ restoreTabs: false }));
  expect(note().textContent).toBe("Nothing installs until you choose Install and restart.");
});

it("a_stored_later_that_is_not_a_version_hides_nothing", () => {
  localStorage.setItem(LATER_KEY, "0.2.1-beta.2");
  expect(readLater()).toBe("0.2.1-beta.2");
  for (const bad of ["", `0.2.1-${"x".repeat(80)}`]) {
    localStorage.setItem(LATER_KEY, bad);
    expect(readLater()).toBeNull();
  }
});

it("unsaved_work_blocks_install_until_it_is_saved_or_closed", async () => {
  await act(() => checkNow());
  useUi.setState({ editorDirty: "web-01" });
  render(<UpdateCard />);
  const button = () => screen.getByRole("button", { name: "Install and restart" });
  expect(screen.getByText("Save or close web-01 first.")).toBeInTheDocument();
  expect(button()).toBeDisabled();
  // A file being edited in a local app counts too.
  act(() => {
    useUi.setState({ editorDirty: null });
    useEdits.setState({ rows: { k: { tabId: "t", name: "nginx.conf", editId: "e", note: "", stopping: false } } });
  });
  expect(screen.getByText("Save or close nginx.conf first.")).toBeInTheDocument();
  expect(button()).toBeDisabled();
  // And a snippet with changes in the Snippets tab.
  act(() => {
    useEdits.setState({ rows: {} });
    useUi.setState({ snippetDirty: "uptime" });
  });
  expect(screen.getByText("Save or close uptime first.")).toBeInTheDocument();
  act(() => useUi.setState({ snippetDirty: null }));
  expect(screen.queryByText(/^Save or close/)).toBeNull();
  expect(button()).toBeEnabled();
});

it("install_itself_and_settings_about_wait_for_unsaved_work", async () => {
  await act(() => checkNow());
  useUi.setState({ editorDirty: "web-01" });
  // Whichever button asks, nothing downloads.
  await act(() => install());
  expect(commands.installUpdate).not.toHaveBeenCalled();
  expect(useUpdates.getState().installing).toBeNull();
  render(<AboutUpdates />);
  expect(screen.getByText("Save or close web-01 first.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Install and restart" })).toBeDisabled();
});

it("the_card_says_open_sessions_will_close_only_while_one_is_open", async () => {
  await act(() => checkNow());
  useSettings.setState({ restoreTabs: false });
  render(<UpdateCard />);
  const note = () => screen.getByText(/^Nothing installs until you choose Install and restart\./);
  expect(note().textContent).toBe("Nothing installs until you choose Install and restart.");
  // why: only the state matters to the card; the rest of a Session is irrelevant here.
  const up = { state: "up" } as Session;
  act(() => useSessions.setState({ sessions: { a: up } }));
  expect(note().textContent).toBe("Nothing installs until you choose Install and restart. Open sessions will close.");
  act(() => useSessions.setState({ sessions: { a: { ...up, state: "closed" } } }));
  expect(note().textContent).toBe("Nothing installs until you choose Install and restart.");
});
